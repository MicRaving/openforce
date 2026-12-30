// SPDX-License-Identifier: GPL-3.0-or-later
//! The RTS part in the live game (RTS-01, UI-01-45): picking monuments and buildings, the
//! claim, the monument's production, the workers' gather, build and work orders, placing a
//! building from a plan, and the command panel the HUD shows for each.

use std::collections::{BTreeMap, BTreeSet, VecDeque};

use sf_game::rts::{ProductionItem, Resource};
use sf_game::{Cell, World};
use sf_ui::rtspanel::{ActionIcon, RtsAction, RtsButton, RtsView};

use super::Game;

/// The cells a selected figure's rally flags stand at (RTS-01-43): the engine's selection pass
/// (0x007A81D0) adds `Rally` at every cell of the figure's current walk job's waypoint vector
/// (record `+0x20B`, vector `+0x24`; 0x006AE9F0 / 0x006C4E30). The vector holds the whole mark
/// list while it is walked (0x006C4CC0 only moves its index on) and is emptied when its last
/// mark is popped, i.e. when the walk to the last mark starts; a patrol's never empties
/// (FIG-JOB-16). A one-cell order is an ordinary walk with no list (0x006FC5EC -> 0x006FBBFB).
///
/// Ours: the Shift chain is the figure's queue of walk orders (INPUT-01-21), whose marks leave
/// the queue as their walks start, so `remembered` keeps the reached ones while the chain runs;
/// the patrol and attack-move routes (H10) keep their own points.
pub fn waypoint_flags(f: &sf_game::Figure, remembered: &mut Vec<Cell>) -> Vec<Cell> {
    use sf_game::job::{job_flags, JobId};
    if let Some(route) = f.route.as_ref() {
        remembered.clear();
        let open = route.patrol || route.next + 1 < route.points.len();
        return if open && route.points.len() > 1 {
            route.points.clone()
        } else {
            Vec::new()
        };
    }
    let cell = |r: &sf_game::job::JobRecord| Cell::new(r.walk_to.0, r.walk_to.1);
    let mut live: Vec<Cell> = Vec::new();
    // The walk in force: a pending one first (the order not yet taken up), else the current.
    if f.next_job.flags & job_flags::MANUAL_JOB_CHANGE != 0 {
        if f.next_job.id == JobId::GOTO {
            live.push(cell(&f.next_job));
        }
    } else if f.job.id == JobId::GOTO {
        live.push(cell(&f.job));
    }
    live.extend(
        f.order_queue
            .iter()
            .filter(|r| r.id == JobId::GOTO)
            .map(cell),
    );
    if live.len() < 2 {
        // No mark left behind the one walked to: the engine's vector is empty.
        remembered.clear();
        return Vec::new();
    }
    // The same chain walked on (or a mark added behind it): keep the marks already reached.
    let continued = live
        .first()
        .and_then(|first| remembered.iter().position(|c| c == first))
        .filter(|p| {
            remembered
                .get(*p..)
                .is_some_and(|tail| live.starts_with(tail))
        });
    match continued {
        Some(p) => {
            remembered.truncate(p);
            remembered.extend(live);
        }
        None => *remembered = live,
    }
    remembered.clone()
}

/// Names and plan items read from GameData.
#[derive(Clone, Debug, Default)]
pub struct RtsTexts {
    pub buildings: BTreeMap<u8, String>,
    pub units: BTreeMap<u16, String>,
    /// Object names (the monuments, chunk 2050).
    pub objects: BTreeMap<u16, String>,
    /// Portal names by portal id (chunk 2053 `StringID`, 0x0066D290).
    pub portals: BTreeMap<u16, String>,
    /// The plan item of each building type and each army unit (chunk 2003 `BuildingID`,
    /// `UnitID`; the first row wins).
    pub building_plan: BTreeMap<u8, u16>,
    pub unit_plan: BTreeMap<u16, u16>,
    /// Good names (chunk 2044).
    pub goods: BTreeMap<u8, String>,
    /// The rune item of each worker creature (2003 `ItemType1` 2 with a `CreoID`; the first
    /// row wins): the picture of a worker in the monument's queue.
    pub rune_item: BTreeMap<u16, u16>,
    /// The name of each worker creature: the text of the unit item (2003 `ItemType1` 3) that
    /// carries the creature ("Human Worker"); a figure made from a creature has no unit row.
    pub creature_name: BTreeMap<u16, String>,
    /// The army-level button's tooltip title (UI string `0x19E0` "Increases the unit limit",
    /// 0x00A46AC0).
    pub upgrade: String,
    /// The monument window's short hints by UI string id ([`MONUMENT_HINTS`], UI-01-362).
    pub hints: BTreeMap<u16, String>,
    /// The building upgrades' names by upgrade id (chunk 2036 `StringID`, 0x00A46330).
    pub upgrade_name: BTreeMap<u16, String>,
    /// The Abandon confirm's question by request kind (0x009DE450: 0 `0x11A6` a race monument,
    /// 1 `0x11A7` one with units of the race, 2 `0x11A8` the hero monument).
    pub release_ask: [String; 3],
    /// The destroy-building button's hint (text 4553 "Destroy building", 0x00A49760) and the
    /// confirm's question (text 8218 "Really destroy this building?", RTS-01-98).
    pub destroy_tip: String,
    /// The rune places' hints on an unclaimed monument (UI strings 0x11CE "Claim Monument",
    /// 0x11DA "Open Runeboard", 0x1BAD "Enemies are somewhere close.", 0x00A4FBB0).
    pub claim_tip: String,
    pub runeboard_tip: String,
    pub enemies_tip: String,
    pub destroy_ask: String,
    /// The bindstone window's lines (0x00A4FBB0): short hints for Bind (UI string `0x19B7`,
    /// extended row `0x17D`) and Travel (`0x19E3`, `0x17C`), and the out-of-reach line from
    /// extended row `0x114`.
    pub bindstone: [String; 3],
    /// The kill key's question (UI string `0x11AF` "Really kill selected Unit(s)?") and the
    /// quickload key's (`0x1BB8` "Load game?"), UI-01-370.
    pub kill_ask: String,
    pub load_ask: String,
    /// The mode refusals of the save/load shortcuts (UI strings 0x1C78 / 0x1C7B, text rows
    /// 0x903F / 0x906D): "You are not allowed to save/load in this mode" (UI-01-378).
    pub save_refused: String,
    pub load_refused: String,
    /// The confirm's OK and Cancel (`0x11D1`, `0x1139`, the travel window's button strings;
    /// which strings `ConfirmDialog` itself shows is unread).
    pub confirm_ok: String,
    pub confirm_cancel: String,
    /// The install's word for "Level" (UI `0x1149`; UIG-13), shown before a production's level.
    pub level_word: String,
    /// The words of a building's and a deposit's state lines.
    pub state: StateWords,
}

/// The words of the state lines the pointer's box and the building panel show, from the
/// install's text table (chunk 2016) in the text language. The lines themselves are ours, so
/// the engine names no string for them; each takes the row that says the same thing.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct StateWords {
    /// Text `0x1137` "Life", the word the character windows and the portrait's hint show.
    pub life: String,
    /// Text `0x195B` "under construction", the word behind an unfinished building in the unit
    /// tooltip's requirement list (0x009DA2B0).
    pub building: String,
    /// Text 20117 "Number of Workers". The table has no plain plural "Workers".
    pub workers: String,
    /// Text `0x11C5` "Amount". The table has no word for what is left of a deposit.
    pub amount: String,
    /// Text 24191 "Upgrade in progress".
    pub upgrading: String,
}

impl Default for StateWords {
    fn default() -> Self {
        Self::from_texts(&Default::default())
    }
}

impl StateWords {
    /// The rows of a text table by id. A missing row falls back to the shipped English text; a
    /// word opens its line, so its first letter is a capital in every language.
    pub fn from_texts(texts: &std::collections::HashMap<u16, String>) -> Self {
        let word = |id: u16, english: &str| {
            let text = texts
                .get(&id)
                .map(|t| t.trim())
                .filter(|t| !t.is_empty())
                .unwrap_or(english);
            let mut rest = text.chars();
            rest.next().map_or_else(String::new, |first| {
                first.to_uppercase().chain(rest).collect()
            })
        };
        Self {
            life: word(0x1137, "Life"),
            building: word(0x195B, "under construction"),
            workers: word(20117, "Number of Workers"),
            amount: word(0x11C5, "Amount"),
            upgrading: word(24191, "Upgrade in progress"),
        }
    }

    fn life_line(&self, now: u32, max: u32) -> String {
        format!("{}: {now}/{max}", self.life)
    }

    fn building_line(&self, percent: u32) -> String {
        format!("{}: {percent}%", self.building)
    }

    fn workers_line(&self, now: u32, max: u32) -> String {
        format!("{}: {now}/{max}", self.workers)
    }

    fn amount_line(&self, amount: u32) -> String {
        format!("{}: {amount}", self.amount)
    }

    fn upgrading_line(&self, upgrade: &str) -> String {
        format!("{}: {upgrade}", self.upgrading)
    }
}

/// The short hints of the monument window, UI string id and the shipped English text a world
/// without a text table falls back to: too far, claim, release, open the rune board, enemies by
/// the stone (0x00A4AEE0, 0x00A4E420, 0x00A4FBB0), and the bindstone's bind and travel buttons.
pub const MONUMENT_HINTS: [(u16, &str); 7] = [
    (HINT_TOO_FAR, "Your Avatar must get closer to the Monument"),
    (HINT_CLAIM, "Claim Monument"),
    (HINT_RELEASE, "Abandon Monument"),
    (HINT_RUNEBOARD, "Open Runeboard"),
    (HINT_ENEMIES, "Enemies are somewhere close."),
    (HINT_BIND, "Activate this Bindstone"),
    (HINT_TRAVEL, "Travel to Bindstone"),
];
pub const HINT_TOO_FAR: u16 = 0x11CB;
pub const HINT_CLAIM: u16 = 0x11CE;
pub const HINT_RELEASE: u16 = 0x11CF;
pub const HINT_RUNEBOARD: u16 = 0x11DA;
pub const HINT_ENEMIES: u16 = 0x1BAD;
pub const HINT_BIND: u16 = 0x19B7;
pub const HINT_TRAVEL: u16 = 0x19E3;

impl RtsTexts {
    /// A short hint of the monument window ([`MONUMENT_HINTS`]) in the player's language.
    pub fn hint(&self, id: u16) -> String {
        self.hints
            .get(&id)
            .filter(|t| !t.is_empty())
            .cloned()
            .or_else(|| {
                MONUMENT_HINTS
                    .iter()
                    .find(|(k, _)| *k == id)
                    .map(|(_, english)| (*english).to_string())
            })
            .unwrap_or_default()
    }

    /// Why a claim was refused, in the window's line: the two reasons the original has a sentence
    /// for are its own; the others are ours.
    pub fn claim_text(&self, why: sf_game::rts::ClaimError) -> String {
        use sf_game::rts::ClaimError as E;
        match why {
            E::TooFar => self.hint(HINT_TOO_FAR),
            E::EnemiesNear => self.hint(HINT_ENEMIES),
            E::Held => "Another player holds the monument".into(),
            E::NoAvatar | E::NoSuchMonument => "Nobody can claim it".into(),
        }
    }

    pub fn from_database(db: &sf_data::Database) -> RtsTexts {
        Self::from_database_in(db, sf_data::language::text_language())
    }

    fn from_database_in(db: &sf_data::Database, language: u8) -> RtsTexts {
        let texts = db.text_map(language);
        let name = |id: Option<u16>| id.and_then(|i| texts.get(&i).cloned());
        // The extended tooltip row's body text (chunk 2059).
        let ext_body = |id: u16| -> String {
            db.table(2059)
                .and_then(|t| {
                    t.iter().find_map(|r| {
                        (r.u16("ID") == Some(id)).then(|| {
                            r.u16("TextStringId")
                                .and_then(|b| texts.get(&b))
                                .cloned()
                                .unwrap_or_default()
                        })
                    })
                })
                .unwrap_or_default()
        };
        // Chunk 2058 maps a UI string id to its text row; the first row of an id counts.
        let mut ui: BTreeMap<u16, String> = BTreeMap::new();
        if let Some(t) = db.table(2058) {
            let wanted = |id: u16| id == 0x19E0 || MONUMENT_HINTS.iter().any(|(k, _)| *k == id);
            for r in t.iter() {
                if let (Some(id), Some(n)) = (
                    r.u16("ID").filter(|id| wanted(*id)),
                    name(r.u16("StringID")),
                ) {
                    ui.entry(id).or_insert(n);
                }
            }
        }
        let mut out = RtsTexts {
            upgrade: ui.remove(&0x19E0).unwrap_or_default(),
            hints: ui,
            release_ask: [0x11A6, 0x11A7, 0x11A8]
                .map(|id| texts.get(&id).cloned().unwrap_or_default()),
            destroy_tip: texts.get(&4553).cloned().unwrap_or_default(),
            claim_tip: texts.get(&4558).cloned().unwrap_or_default(),
            runeboard_tip: texts.get(&4570).cloned().unwrap_or_default(),
            enemies_tip: texts.get(&27761).cloned().unwrap_or_default(),
            destroy_ask: texts.get(&8218).cloned().unwrap_or_default(),
            bindstone: [
                String::new(),
                String::new(),
                ext_body(sf_ui::tipdata::rts::BIND_TOO_FAR),
            ],
            // Chunk 2058 maps the UI strings 0x11AF and 0x1BB8 to these rows.
            kill_ask: texts.get(&4527).cloned().unwrap_or_default(),
            load_ask: texts.get(&28093).cloned().unwrap_or_default(),
            // Chunk 2058 maps the UI strings 0x1C78 and 0x1C7B to these rows.
            save_refused: texts.get(&36927).cloned().unwrap_or_default(),
            load_refused: texts.get(&36973).cloned().unwrap_or_default(),
            confirm_ok: texts.get(&0x11D1).cloned().unwrap_or_else(|| "OK".into()),
            confirm_cancel: texts
                .get(&0x1139)
                .cloned()
                .unwrap_or_else(|| "Cancel".into()),
            level_word: texts
                .get(&sf_ui::text::words::LEVEL)
                .cloned()
                .unwrap_or_else(|| "Level".into()),
            state: StateWords::from_texts(&texts),
            ..RtsTexts::default()
        };
        out.bindstone[0] = out.hint(HINT_BIND);
        out.bindstone[1] = out.hint(HINT_TRAVEL);
        if let Some(t) = db.table(2029) {
            for r in t.iter() {
                if let (Some(id), Some(n)) = (r.u16("BuildingID"), name(r.u16("StringID"))) {
                    out.buildings.entry(id.to_le_bytes()[0]).or_insert(n);
                }
            }
        }
        if let Some(t) = db.table(2036) {
            for r in t.iter() {
                if let (Some(id), Some(n)) = (r.u16("UpgradeID"), name(r.u16("StringID"))) {
                    out.upgrade_name.entry(id).or_insert(n);
                }
            }
        }
        if let Some(t) = db.table(2024) {
            for r in t.iter() {
                if let (Some(id), Some(n)) = (r.u16("UnitID"), name(r.u16("StringID"))) {
                    out.units.entry(id).or_insert(n);
                }
            }
        }
        if let Some(t) = db.table(2050) {
            for r in t.iter() {
                if let (Some(id), Some(n)) = (r.u16("ObjectID"), name(r.u16("StringID"))) {
                    out.objects.entry(id).or_insert(n);
                }
            }
        }
        if let Some(t) = db.table(2053) {
            for r in t.iter() {
                if let (Some(id), Some(n)) = (r.u16("PortalID"), name(r.u16("StringID"))) {
                    out.portals.entry(id).or_insert(n);
                }
            }
        }
        if let Some(t) = db.table(2044) {
            for r in t.iter() {
                if let (Some(id), Some(n)) = (r.u8("ID"), name(r.u16("StringID"))) {
                    out.goods.entry(id).or_insert(n);
                }
            }
        }
        if let Some(t) = db.table(2003) {
            for r in t.iter() {
                let Some(item) = r.u16("ItemID") else {
                    continue;
                };
                if let Some(b) = r.u16("BuildingID").filter(|b| *b != 0) {
                    out.building_plan.entry(b.to_le_bytes()[0]).or_insert(item);
                }
                if let Some(u) = r.u16("UnitID").filter(|u| *u != 0) {
                    out.unit_plan.entry(u).or_insert(item);
                }
                if r.u8("ItemType1") == Some(3) {
                    if let (Some(creo), Some(n)) =
                        (r.u16("CreoID").filter(|c| *c != 0), name(r.u16("StringID")))
                    {
                        out.creature_name.entry(creo).or_insert(n);
                    }
                }
                if r.u8("ItemType1") == Some(2) {
                    if let Some(creo) = r.u16("CreoID").filter(|c| *c != 0) {
                        out.rune_item.entry(creo).or_insert(item);
                    }
                }
            }
        }
        out
    }

    pub(super) fn building(&self, kind: u8) -> String {
        self.buildings
            .get(&kind)
            .cloned()
            .unwrap_or_else(|| format!("Building {kind}"))
    }

    pub(super) fn cost_text(&self, cost: &[(u8, u16)]) -> String {
        cost.iter()
            .map(|(g, n)| {
                let good = self
                    .goods
                    .get(g)
                    .cloned()
                    .unwrap_or_else(|| format!("good {g}"));
                format!("{n} {good}")
            })
            .collect::<Vec<_>>()
            .join(", ")
    }

    pub(super) fn good(&self, good: u8) -> String {
        self.goods
            .get(&good)
            .cloned()
            .unwrap_or_else(|| format!("good {good}"))
    }
}

/// One placement queued with a shift click on the ground (UI-01-53): the plan and the cell it
/// goes to. It starts as soon as the nearest idle workers exist, as many as the building's
/// `MaxWorkers` allows.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct QueuedBuild {
    pub kind: u8,
    pub cell: Cell,
    /// The angle the player had turned it to when they queued it (degrees, r63 item 15): the
    /// placement command carries the angle it was chosen with.
    pub angle: u16,
}

/// What a placement was asked for by ([`PlaceWhat`]): the window's own intent, which the world's
/// answer ([`PlaceIntent`]) then runs.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PlaceWhat {
    /// The player's ground click: a plain one puts the plan away and closes the global menu, a
    /// worker-row shift click keeps the plan armed (UI-01-134).
    Click { keep_chosen: bool },
    /// A plan the build queue started (`Game::start_queued_builds`): its place leaves the queue
    /// and the site joins the queue row.
    Queued,
}

impl PlaceWhat {
    /// Whether the plan stays armed after the site is placed.
    fn keeps_the_plan(self) -> bool {
        matches!(self, PlaceWhat::Click { keep_chosen: true })
    }

    fn is_queued(self) -> bool {
        matches!(self, PlaceWhat::Queued)
    }
}

/// The build command's figure list (`Command::PlaceBuilding`'s `ready`): the player's **selection
/// in its own order**, then every worker the menu adds that is not in it yet. The engine's place
/// command hands one list - `0x006A29E0`'s, the player's selection - to the building add, which
/// takes its **first figure's level** (`0x006FBE11` -> `(*list)[0]` -> `0x006792B0`; the hero
/// counts like any figure) and to the go-to-work of every entry, whose validator refuses
/// non-workers (`0x006FD4C7` -> `0x006F9CB3`). So the hero's place in this list decides a site's
/// level while only the workers build it.
pub(super) fn build_list(selection: &[u16], workers: Vec<u16>) -> Vec<u16> {
    let mut ready = selection.to_vec();
    for w in workers {
        if !ready.contains(&w) {
            ready.push(w);
        }
    }
    ready
}

/// A placement the window queued whose answer has not arrived, with the crew the command sent
/// (the note counts them). A single game answers inside the click; a session returns the answer
/// with the tick it applied the command at (`mp_step`, MP-01-17), so the note, the plan and the
/// queue follow the world's answer instead of the click.
///
/// `speaker` is the placement's representative in the build command's figure list (the build-house
/// tool's `0x00A367D0` speaks message 103 for the first figure of that list), kept until the answer
/// because a tick passes between click and answer in a session.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct PlaceIntent {
    pub what: PlaceWhat,
    pub crew: u16,
    pub speaker: Option<u16>,
}

/// A world object the player clicked that is neither a figure, a monument nor a building: a
/// resource deposit or a portal. Both get the original's selection ring (0x00887F30, sized by
/// `sql_object.lua`'s `selectionscaling`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SelectedObject {
    /// An object id in `World::rts.objects.resources`.
    Resource(u16),
    /// An index into `World::portals`.
    Portal(usize),
}

/// The world radius a portal is picked within (r63, item 14): its select size through the
/// mouse-over ring's rule, `max(1, select_size) * 0.5` world units - `select_size(0x30A)` is 8.0.
const PORTAL_PICK_RADIUS: f32 = 4.0;

/// The first map-object kind: a monument or bindstone (0x301, 0x303..=0x309, and a mod race's
/// kind) is at or above it and takes its own model's picture in the detail view
/// (UI-01-R28-monsel-1); every building kind is below.
const MONUMENT_KIND_MIN: u16 = 0x300;

/// The view counts as standing at a monument within this distance of it, in world units on the
/// ground (0x009EDA40 compares the squared distance with 100.0; a cell is 1.4 units).
const AT_MONUMENT: f32 = 10.0;

/// Whether the view's target is at `cell` for the monument button's right click.
fn view_is_at(target: [f32; 2], cell: Cell) -> bool {
    let size = sf_render::std_camera::CELL_SIZE;
    let [x, y] = target;
    (x - f32::from(cell.x) * size).hypot(y - f32::from(cell.y) * size) <= AT_MONUMENT
}

/// The monument the button stands at: the remembered one while the player holds it, else the first.
fn button_monument(own: &[u16], remembered: Option<u16>) -> Option<u16> {
    remembered
        .filter(|m| own.contains(m))
        .or_else(|| own.first().copied())
}

/// What the button's left click selects (0x009F3200): the button's monument, the next one when that
/// is `selected`; nothing when that would select the selected one again.
fn monument_to_select(own: &[u16], remembered: Option<u16>, selected: Option<u16>) -> Option<u16> {
    let current = button_monument(own, remembered)?;
    let next = if selected == Some(current) {
        super::keys::next_monument(own, selected)?
    } else {
        current
    };
    (selected != Some(next)).then_some(next)
}

#[cfg(test)]
mod monument_button_tests {
    use super::*;

    #[test]
    fn the_button_selects_its_monument_first_and_the_next_one_after() {
        let own = [5, 9, 12];
        assert_eq!(monument_to_select(&own, None, None), Some(5));
        assert_eq!(monument_to_select(&own, Some(5), Some(5)), Some(9));
        assert_eq!(monument_to_select(&own, Some(12), Some(12)), Some(5));
        // Another monument clicked in the world: back to the button's own.
        assert_eq!(monument_to_select(&own, Some(9), Some(5)), Some(9));
        // The remembered one was lost.
        assert_eq!(monument_to_select(&own, Some(77), None), Some(5));
        assert_eq!(monument_to_select(&[5], Some(5), Some(5)), None);
        assert_eq!(monument_to_select(&[], Some(5), None), None);
    }

    #[test]
    fn the_view_is_at_a_monument_within_ten_units() {
        let cell = Cell::new(100, 100);
        assert!(view_is_at([140.0, 150.0], cell));
        assert!(!view_is_at([140.0, 150.1], cell));
        assert!(view_is_at([147.0, 147.0], cell));
        assert!(!view_is_at([147.1, 147.1], cell));
    }
}

/// What the in-game confirm box asks (0x009DE450's kinds; `play/confirm.rs`, UI-01-370).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Asked {
    /// Give a monument up (kinds 0 and 2, UI-01-118); `hero` names the hero monument.
    Release { object: u16, hero: bool },
    /// Destroy a building (kind 10, RTS-01-98): the button and the K key.
    Destroy(u16),
    /// Kill the selected figures (kind 7): the K key.
    KillFigures,
    /// Load the quicksave (kind 11): the F9 key.
    Quickload,
    /// Saving is not allowed in this mode (kind 0x14, text 0x1C78): the F7 quicksave and the
    /// F12 save menu when the session's flags refuse saving (UI-01-378).
    SaveRefused,
    /// Loading is not allowed in this mode (kind 0x15, text 0x1C7B): the F9 quickload outside a
    /// single-player campaign (UI-01-378).
    LoadRefused,
}

/// What the RTS part of the game holds besides the world.
#[derive(Clone, Debug, Default)]
pub struct RtsUi {
    pub texts: RtsTexts,
    /// The selected building (index), when one is.
    pub building: Option<u16>,
    /// The selected monument (object id), when one is.
    pub monument: Option<u16>,
    /// The monument the monument button stands at (the main window's +0x88EC, UI-01-276): its left
    /// click selects this one, or the next when it is selected; its right click centres the view
    /// on it. `None`, or one the player lost: the first of the player's.
    pub button_monument: Option<u16>,
    /// The selected resource object (object id) or portal (index into [`World::portals`]), when
    /// one is: neither has a HUD window, but both take the original's selection ring.
    pub object: Option<SelectedObject>,
    /// The building type a plan was chosen for; the next left click places it, a shift left click
    /// queues the placement (UI-01-53).
    pub placing: Option<u8>,
    /// The chosen plan came from the selected workers' own command row, not from the global
    /// build menu (UI-01-52, ours): the two are separate. The worker's row is the engine's build
    /// command - the click sends exactly the player's selection (0x006FBE11) and there is no
    /// plan queue - while the menu fills the crew with idle workers and owns the queue.
    pub placing_via_worker: bool,
    /// The placement's turn in degrees, kept as a float while the player turns it: the engine's
    /// middle drag is -0.015 rad per mouse count (0x00A35CC0), which whole degrees would round
    /// away; ctrl+wheel turns it in steps (ours). The mask and the command take whole degrees
    /// ([`Game::placing_angle`]).
    pub placing_turn: f32,
    /// How many placement previews this window has begun: the start turn takes `rand() % 40`
    /// (0x00A379B0 through 0x00AB6779), drawn here from the count, view side only - never the
    /// sim's random numbers (tips213).
    pub place_rolls: u32,
    /// The global build menu (UI-01-52).
    pub build_menu_open: bool,
    /// The board scrolled up this many pixels in the build menu (the wheel over the panel).
    pub build_menu_scroll: u32,
    /// The race button the global build menu shows (0 = none chosen: the first race with plans).
    pub build_menu_race: u8,
    /// The placements shift clicks queued, front first.
    pub build_queue: VecDeque<QueuedBuild>,
    /// The placements the window sent whose answer has not arrived yet, front first (the
    /// window's own intent, not sim state): a session's answer comes with the tick that applied
    /// the command (MP-01-17).
    pub place_intents: VecDeque<PlaceIntent>,
    /// The building sites the queue started (building indices, start order) that still stand
    /// under construction: the queue row shows them with their progress and builders
    /// ([`Game::queue_items`], ours).
    pub queue_sites: Vec<u16>,
    /// The monument the hero walks to, to claim it on arrival.
    pub pending_claim: Option<u16>,
    /// The question the in-game confirm box asks now (0x009DE450).
    pub asked: Option<Asked>,
    /// The monument a rally point is being set for (INPUT-01-25, command `0xFD4`): the tool is
    /// armed and the next left click chooses the cell its produced figures walk to.
    pub rally: Option<u16>,
    /// The rally clicks whose `RallyFade` still plays (RTS-01-43, 0x00A39A40): the clicked cell
    /// and the sim tick of the click. Dropped once [`sf_render::live::RALLY_FADE_SECONDS`] passed.
    pub rally_fades: Vec<(Cell, u64)>,
    /// The ground clicks whose `Cursor` dust still plays (EFFECT-02-16, 0x00A3F780 ->
    /// 0x007A58F0): the clicked cell and the sim tick of the click. Dropped once
    /// [`sf_render::live::CURSOR_EFFECT_SECONDS`] passed. Render-side only: nothing here is
    /// queued to the sim, so the world hash never moves.
    pub click_dusts: Vec<(Cell, u64)>,
    /// The waypoint list each figure walks, as the engine's walk job keeps it (FIG-JOB-16): the
    /// marks already reached stay in it until the chain ends. Our queue drops a mark once its
    /// walk starts, so the list is remembered here ([`waypoint_flags`]).
    pub marks: BTreeMap<u16, Vec<Cell>>,
    /// Where the claim walk goes (`None` for the panel's Claim button, which walks nowhere).
    pub claim_spot: Option<Cell>,
    /// The buildings drawn so far (placed after the scene was built).
    pub drawn: Vec<u16>,
    /// The buildings that fell under attack whose scene nodes are already hidden, with the
    /// kind and cell their node was labelled with (RTS-01-32; ours: the mesh goes at once).
    pub fallen_hidden: BTreeMap<u16, (u8, Cell)>,
    /// Frames in which a fallen building's body was drawn sinking while the pieces setting was on
    /// and its debris was not yet shown (the scenario probe `rts.sunk_before_debris`).
    pub sunk_before_debris: u32,
    /// A line for the panel (what the last order did).
    pub note: String,
    /// The placement preview and the building pick (RTS-01-18).
    pub preview: super::rts_place::Preview,
    /// The ghosts of the shift-queued plans (render only, never in the sim).
    pub ghosts: super::plan_ghosts::PlanGhosts,
    /// The nodes of the buildings placed in play and the drawables built for them (RTS-01-22).
    pub construction: Construction,
    /// The walks the order trails drew, by `[from.x, from.y, to.x, to.y, buildings]` (RTS-01-38).
    pub trail_paths: std::cell::RefCell<std::collections::HashMap<[u16; 5], Vec<Cell>>>,
}

/// What a tick added to the drawn world (`OPENFORCE_PROFILE`, placestutter20): counts that do
/// not depend on the machine's load. What the scene gains is also what the renderer's next
/// hand-over uploads ([`Game::take_scene_growth`]).
struct PlacementWork {
    began: std::time::Instant,
    library_reads: u64,
    meshes: usize,
    materials: usize,
    textures: usize,
    #[cfg(feature = "alloc-count")]
    allocs: (u64, u64),
}

impl PlacementWork {
    fn take(game: &Game) -> PlacementWork {
        PlacementWork {
            library_reads: sf_render::objects::LIBRARY_LOADS
                .load(std::sync::atomic::Ordering::Relaxed),
            meshes: game.live.scene.meshes.len(),
            materials: game.live.scene.materials.len(),
            textures: game.live.scene.textures.len(),
            #[cfg(feature = "alloc-count")]
            allocs: crate::alloc_count::snapshot(),
            began: std::time::Instant::now(),
        }
    }

    fn report(self, game: &Game) {
        let ms = self.began.elapsed().as_secs_f64() * 1000.0;
        let reads = sf_render::objects::LIBRARY_LOADS.load(std::sync::atomic::Ordering::Relaxed)
            - self.library_reads;
        let scene = &game.live.scene;
        let new_meshes = scene.meshes.get(self.meshes..).unwrap_or_default();
        let vertices: usize = new_meshes.iter().map(|m| m.vertices.len()).sum();
        // Cumulative, as the slow-frame line prints them: the command that places the building
        // applies before the tick this reports on.
        let rebuilds = sf_game::world::QUAD_REBUILDS.load(std::sync::atomic::Ordering::Relaxed);
        let rebuild_ms = sf_game::world::QUAD_REBUILD_NS.load(std::sync::atomic::Ordering::Relaxed)
            as f64
            / 1.0e6;
        let texture_bytes: usize = scene
            .textures
            .get(self.textures..)
            .unwrap_or_default()
            .iter()
            .map(|t| t.bytes())
            .sum();
        #[allow(unused_mut)]
        let mut line = format!(
            "profile: placement work (tick {}): library reads {reads}, new meshes {} ({vertices} vertices), \
             new materials {}, new textures {} ({} KiB); \
             coarse tree rebuilds so far {rebuilds} ({rebuild_ms:.1} ms)",
            game.sim_tick(),
            new_meshes.len(),
            scene.materials.len() - self.materials,
            scene.textures.len() - self.textures,
            texture_bytes / 1024,
        );
        #[cfg(feature = "alloc-count")]
        {
            let now = crate::alloc_count::snapshot();
            line.push_str(&format!(
                ", window-thread allocations {} ({} KiB)",
                now.0.saturating_sub(self.allocs.0),
                now.1.saturating_sub(self.allocs.1) / 1024
            ));
        }
        eprintln!("{line}; rts_tick {ms:.1} ms");
    }
}

/// The buildings placed in play: their body, decal and scaffold nodes.
#[derive(Default)]
pub struct Construction {
    pub nodes: BTreeMap<u16, sf_render::objects::BuildingNodes>,
    pub(crate) cache: sf_render::objects::DrawableCache,
    pub(crate) library: Option<sf_render::objects::ObjectLibrary>,
    /// The preview meshes the plan warm-up merged, by kind: a plan's first click only makes
    /// its node ([`Game::ensure_preview`]).
    pub(crate) previews: BTreeMap<u8, usize>,
    /// The background plan warm-up.
    pub(crate) warm: crate::play::plan_warm::PlanWarm,
}

impl Clone for Construction {
    /// The nodes are kept; the drawable cache starts empty (it only saves rebuilding meshes).
    fn clone(&self) -> Self {
        Construction {
            nodes: self.nodes.clone(),
            ..Construction::default()
        }
    }
}

impl std::fmt::Debug for Construction {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Construction")
            .field("nodes", &self.nodes.len())
            .finish()
    }
}

impl Game {
    /// Give the RTS part its names and plan items.
    #[cfg(test)]
    pub(crate) fn rts_texts(&self) -> &RtsTexts {
        &self.rts.texts
    }

    pub fn set_rts_texts(&mut self, texts: RtsTexts) {
        self.rts.texts = texts;
    }

    pub(super) fn player(&self) -> u16 {
        self.figure(self.hero).map_or(1, |f| f.owner)
    }

    /// The selected figures that are the player's workers.
    pub fn selected_workers(&self) -> Vec<u16> {
        let player = self.player();
        self.selection
            .iter()
            .copied()
            .filter(|s| {
                self.world.is_worker(*s)
                    && self.figure(*s).is_some_and(|f| {
                        // A summoned pet (kind 12) is in the sim's civilian set, but it is no
                        // worker: no worker order goes to it.
                        f.owner == player && f.job.task != sf_game::figure::KIND_PET
                    })
            })
            .collect()
    }

    /// The race whose plans the bottom row shows, or `None` for no row (UI-01-302).
    /// The engine's row holds only what every selected figure of the player's has (`0x009E2420`
    /// in its intersecting mode, the only one the HUD sets, 0x009DD1C0). Its figures' lists
    /// (`0x009E2350`, `0x009DF220`) are a plain worker's build actions, the avatar's and a rune
    /// hero's spells, and nothing for anyone else - so the plans show only while every selected
    /// own figure is a plain worker, of one race (the six build actions 9..14 are one per race:
    /// inference from the six plan pages, not read from the data).
    fn plan_row_race(&self) -> Option<u8> {
        let player = self.player();
        let mut race = None;
        for slot in &self.selection {
            let Some(f) = self.figure(*slot).filter(|f| f.owner == player) else {
                continue;
            };
            if f.job.task != sf_game::rts::task::WORKER || !self.world.is_worker(*slot) {
                return None;
            }
            match race {
                None => race = Some(f.race),
                Some(r) if self.world.engine_race(r) != self.world.engine_race(f.race) => {
                    return None
                }
                Some(_) => {}
            }
        }
        race
    }

    /// The races whose boards the global build menu shows: every race the player has a worker
    /// of, else the hero's race. The hero's race only stands in while the player has no worker:
    /// the avatar's race byte is 0 (RACE-01), which the plan table reads as the human page, so
    /// adding it always gave a dwarf or orc player the human plans too (the menu is ours,
    /// UI-01-52; the original's plan row opens from a worker's own race).
    pub(super) fn build_menu_races(&self) -> Vec<u8> {
        let player = self.player();
        let mut races: Vec<u8> = self
            .world
            .figures()
            .filter(|(i, f)| f.owner == player && self.world.is_worker(*i))
            .map(|(_, f)| f.race)
            .collect();
        if races.is_empty() {
            if let Some(f) = self.figure(self.hero) {
                races.push(f.race);
            }
        }
        races.sort_unstable();
        races.dedup();
        races
    }

    /// Whether the player's plan board holds `kind` for any race the player builds with: the
    /// plans the engine's command row offers (RTS-01-17, `World::building_plans`). A plan off
    /// the board has no button, so it cannot be chosen from the window at all.
    fn plan_on_board(&self, player: u16, kind: u8) -> bool {
        self.build_menu_races()
            .into_iter()
            .any(|race| self.world.building_plans(player, race).contains(&kind))
    }

    /// The global build menu (UI-01-52): every plan the player's boards hold, grouped by the
    /// plans' requirement chain (Tier 1 = no other building, Tier 2 = needs a Tier-1 building,
    /// ...). The entries come from chunks 2029 (`DependentBuildingID`) and 2031 (cost).
    pub fn build_menu_view(&self) -> sf_ui::BuildMenuView {
        let player = self.player();
        let Some(catalog) = self.world.rts.catalog.as_ref() else {
            return sf_ui::BuildMenuView::default();
        };
        let requires: BTreeMap<u8, u16> = catalog
            .buildings
            .iter()
            .map(|(kind, def)| (*kind, def.requires))
            .collect();
        let mut seen = std::collections::BTreeSet::new();
        let mut entries = Vec::new();
        // How many of each kind the player has standing (a site under construction included):
        // one pass over the buildings, not a scan per entry. Ours, unread: r63c narrowed this
        // to finished buildings citing 0x006D6A80, which is a record-slot allocator and shows no
        // COMPLETE flag (lead review r63c), so r64 restores the r63 count the owner saw.
        let built: BTreeMap<u8, u32> = self
            .world
            .buildings
            .iter()
            .filter(|(_, b)| b.owner == player)
            .fold(BTreeMap::new(), |mut counts, (_, b)| {
                *counts.entry(b.kind).or_insert(0) += 1;
                counts
            });
        // One button per race that has plans on the board; the menu lists the chosen race's
        // plans (polish12 hud12 f: "separated per race, one button each", as the inventory's
        // plans page does). The first race stands in until a button is chosen.
        let tabs: Vec<u8> = self
            .build_menu_races()
            .into_iter()
            .filter(|race| !self.world.building_plans(player, *race).is_empty())
            .collect();
        let race = if tabs.contains(&self.rts.build_menu_race) {
            self.rts.build_menu_race
        } else {
            tabs.first().copied().unwrap_or(0)
        };
        for race in tabs.iter().copied().filter(|r| *r == race) {
            for kind in self.world.building_plans(player, race) {
                if !seen.insert(kind) {
                    continue;
                }
                let Some(def) = catalog.buildings.get(&kind) else {
                    continue;
                };
                let (enabled, requires_text) = if !self.world.building_requirement_met(player, kind)
                {
                    let next = u8::try_from(def.requires).unwrap_or(0);
                    (
                        false,
                        Some(if next != 0 {
                            self.rts.texts.building(next)
                        } else {
                            "a headquarters".into()
                        }),
                    )
                } else {
                    (self.world.can_afford_building(player, kind).is_ok(), None)
                };
                entries.push(sf_ui::BuildEntry {
                    kind,
                    tier: sf_ui::buildmenu::tier_of(kind, &requires),
                    name: self.rts.texts.building(kind),
                    cost: self.rts.texts.cost_text(&def.cost),
                    requires: requires_text,
                    icon: self.building_icon(kind),
                    built: built.get(&kind).copied().unwrap_or(0),
                    enabled,
                });
            }
        }
        // Tiers group the menu (ours); inside a tier the plans keep the board's own order (the
        // slot order the plans page, the worker's row and a manual reorder define; the original
        // keeps that order in the player's database pages and reads the row from it,
        // UI-01-182), not the building id (polish12 hud12 g). The sort is stable.
        entries.sort_by_key(|e| e.tier);
        let tab_art = tabs.iter().map(|r| self.world.engine_race(*r)).collect();
        let queue = self.queue_items();
        let tab_queued = self.queue_tab_counts(&tabs, &queue);
        sf_ui::BuildMenuView {
            queue,
            tab_queued,
            tabs,
            tab_art,
            race,
            entries,
            selected: self.rts.placing,
            queued: self.rts.build_queue.len(),
            scroll: self.rts.build_menu_scroll,
            // A mod UI may give the panel its own place (UI-MOD-23); the draw, the clicks and
            // the scenario's anchors all read this one view.
            place: self.ui.as_ref().and_then(|ui| ui.build_panel_place()),
        }
    }

    /// The race button of the global build menu: list that race's plans (polish12 hud12 f).
    pub fn choose_build_race(&mut self, race: u8) {
        if self.rts.build_menu_race != race {
            self.rts.build_menu_race = race;
            self.rts.build_menu_scroll = 0;
        }
        self.set_build_menu_view();
    }

    /// Whether the global build menu is up.
    pub fn build_menu_open(&self) -> bool {
        self.rts.build_menu_open
    }

    /// The canvas rectangle of a plan's button in the menu (for the scenario's `click buildmenu`).
    /// `None` while the menu is closed: a closed menu draws no button, so a step that names one
    /// gets no rectangle instead of silently clicking the world where the panel would be.
    pub fn build_menu_area(&self, kind: u8) -> Option<sf_ui::hud::Area> {
        if !self.rts.build_menu_open {
            return None;
        }
        self.build_menu_view().entry_area(kind)
    }

    /// Open or close the global build menu. The menu is a view of the plans: closing it leaves a
    /// chosen plan and the queued placements alone (Escape or a right click cancels those).
    ///
    /// **Opening it puts a plan chosen on the worker's own row away** (RTS-01-103): the two
    /// surfaces never share a chosen plan, so the menu opens with nothing chosen and a shift
    /// click on the ground is the menu's own queue. Before, the row's plan stayed armed
    /// (`placing_via_worker`), the menu drew it as *its* selection (the gold frame, the footer)
    /// and a shift click placed at once with the selection only - the owner's "the two are
    /// still mixed". A plan the menu itself chose stays chosen (closing and reopening the menu
    /// loses no choice), and the waiting placements (`build_queue`) are not touched.
    pub fn toggle_build_menu(&mut self) {
        self.rts.build_menu_open = !self.rts.build_menu_open;
        if self.rts.build_menu_open {
            self.rts.building = None;
            self.rts.monument = None;
            self.rts.build_menu_scroll = 0;
            if self.rts.placing_via_worker {
                self.rts.placing = None;
                self.rts.placing_via_worker = false;
            }
        }
        self.set_build_menu_view();
    }

    /// Scroll the open build menu's board by `rows` (positive is down; the wheel over the panel,
    /// UI-01-52). True when the pointer was over the panel and it took the wheel.
    pub(super) fn scroll_build_menu(&mut self, rows: i32, viewport: (u32, u32)) -> bool {
        if !self.rts.build_menu_open {
            return false;
        }
        let Some((x, y)) = self.cursor else {
            return false;
        };
        let vp = sf_ui::viewport::Viewport::new(viewport.0.max(1), viewport.1.max(1));
        let Some((cx, cy)) = vp.to_canvas(x as i32, y as i32) else {
            return false;
        };
        let mut view = self.build_menu_view();
        if !view.contains(cx, cy) {
            return false;
        }
        self.rts.build_menu_scroll = view.scroll_by(rows);
        self.set_build_menu_view();
        true
    }

    /// Choose a plan in the global build menu (UI-01-52; the menu's layout and the queue are
    /// UI-01-53): the plan is armed, the menu stays up
    /// (its footer names the plan, its cost and a missing requirement) and the next ground click
    /// places it or, with shift, queues the placement. A shift click on the plan is a plain
    /// choose: the shift belongs to the ground click that queues.
    pub fn choose_build(&mut self, kind: u8) {
        let player = self.player();
        // A plan whose required building (2029 `DependentBuildingID`, RTS-01-17) does not stand
        // is not armed: the engine's placement would refuse it (0x006FBE11 -> the 2029 chain),
        // and arming it left the player with a preview that placed nothing and no word why
        // (pt-free3 F3-14: `Place(5)` the sawmill and `Place(1)` the headquarters need the
        // woodcutter, kind 2). The note names the building, as the menu's footer does (UI-01-52).
        if !self.world.building_requirement_met(player, kind) {
            let requires = self
                .world
                .rts
                .catalog
                .as_ref()
                .and_then(|c| c.buildings.get(&kind))
                .map_or(0, |def| def.requires);
            let missing = match u8::try_from(requires) {
                Ok(next) if next != 0 => {
                    let name = self.rts.texts.building(next);
                    if name.is_empty() {
                        "a building".to_string()
                    } else {
                        name
                    }
                }
                _ => "a building".to_string(),
            };
            let note = format!(
                "{}: it needs {} first",
                self.rts.texts.building(kind),
                missing
            );
            self.rts.note = note.clone();
            self.notice(&note);
            return;
        }
        // A plan the player's board does not hold has no button on the command row (RTS-01-17:
        // what is unlocked is what the board holds), so this action can only come from a tool.
        // It is refused with words rather than armed: an armed preview of a plan the player does
        // not own placed a building the engine's own row could never offer (pt-free6 F6-13).
        // Checked after the requirement, so a plan whose requirement is unmet keeps the answer
        // RTS-01-52 gives (the requirement is the engine's own refusal; the board is not tested
        // by its placement at all).
        if !self.plan_on_board(player, kind) {
            let note = format!(
                "{}: this plan is not on your board",
                self.rts.texts.building(kind)
            );
            self.rts.note = note.clone();
            self.notice(&note);
            return;
        }
        self.arm_placement(kind);
        // The global menu's choice (the worker's row sets this after, in `rts_action`).
        self.rts.placing_via_worker = false;
        self.rts.building = None;
        self.rts.monument = None;
        self.set_build_menu_view();
        self.refresh_rts();
    }

    /// The angle the placement preview and the command use, in whole degrees: the start turn
    /// (`arm_placement`, the building's `AngleOffset` in it) and what the middle drag adds
    /// (`0x00A35CC0`, -0.015 rad per mouse count; r63, item 15). The command sends it as it is
    /// (`0x00A367D0`) and the site stores it: nobody adds `AngleOffset` a second time (UI-01-98).
    pub fn placing_angle(&self) -> u16 {
        let turn = self.rts.placing_turn.round() as i32;
        u16::try_from(turn.rem_euclid(360)).unwrap_or(0)
    }

    /// Turn the placement preview by `degrees` (positive turns one way): the engine's middle
    /// drag and the ctrl+wheel step both come here.
    pub(super) fn turn_placement(&mut self, degrees: f32) {
        let turn = (self.rts.placing_turn + degrees) % 360.0;
        self.rts.placing_turn = if turn < 0.0 { turn + 360.0 } else { turn };
    }

    /// Arm a plan's placement preview without touching the queue.
    fn arm_placement(&mut self, kind: u8) {
        self.ensure_preview(kind);
        self.rts.placing = Some(kind);
        // The preview starts turned within 20 degrees of the building's own heading: the original
        // draws (rand() % 40 + 340) mod 360 (0x00A379B0) and adds the building's AngleOffset
        // (chunk 2029, offset 18, through 0x006683C0). A view-side sequence from the count keeps
        // captures repeatable; the sim's RNG is never touched.
        self.rts.place_rolls = self.rts.place_rolls.wrapping_add(1);
        let roll =
            (self.rts.place_rolls.wrapping_mul(0x9E37_79B1) ^ 0x5BD1_E995).rotate_left(13) % 40;
        let own = self
            .world
            .rts
            .catalog
            .as_ref()
            .and_then(|c| c.buildings.get(&kind))
            .map_or(0, |b| b.angle_offset);
        self.rts.placing_turn = ((roll + 340 + u32::from(own)) % 360) as f32;
        self.rts.note = format!(
            "{}: left click places it, shift click queues it",
            self.rts.texts.building(kind)
        );
    }

    /// Push the current menu state to the HUD.
    pub(super) fn set_build_menu_view(&mut self) {
        let menu = self.rts.build_menu_open.then(|| self.build_menu_view());
        if let Some(ui) = self.ui.as_mut() {
            ui.set_build_menu(menu);
        }
        self.sync_plan_marks();
    }

    /// Select a monument (the HUD's monument button or a click on it).
    pub fn select_monument(&mut self, object: Option<u16>) {
        if self.rts.monument != object {
            self.rts.note.clear();
        }
        self.rts.monument = object;
        self.rts.object = None;
        self.rts.building = None;
        self.rts.placing = None;
        self.close_build_menu();
        if object.is_some() {
            self.select(None);
        }
        // The window opens with the selection, not with the next tick (a click on its buttons may
        // follow in the same frame).
        self.refresh_rts();
    }

    /// The player's monuments without the bindstones, in object order.
    fn own_monuments(&self) -> Vec<u16> {
        let player = self.player();
        self.world
            .rts
            .monuments
            .values()
            .filter(|m| m.owner == player && !m.is_bindstone())
            .map(|m| m.object)
            .collect()
    }

    fn monument_cell(&self, object: u16) -> Option<Cell> {
        self.world
            .rts
            .monuments
            .values()
            .find(|m| m.object == object)
            .map(|m| m.cell)
    }

    /// The monument button's left click and its key (0x009F3200, UI-01-276): select the button's
    /// monument, or the next one when that is the selection already; the minimap signals its place.
    /// With one monument that is selected, or with none, nothing happens.
    pub(super) fn monument_button(&mut self) {
        let own = self.own_monuments();
        let Some(next) = monument_to_select(&own, self.rts.button_monument, self.rts.monument)
        else {
            return;
        };
        self.rts.button_monument = Some(next);
        self.select_monument(Some(next));
        if let (Some(cell), Some(ui)) = (self.monument_cell(next), self.ui.as_mut()) {
            ui.add_map_alert(cell, sf_ui::alert_colour::NOTIFY);
        }
    }

    /// The monument button's right click (0x009EDA40, UI-01-276): the view goes to the button's
    /// monument, or to the next one when it is there already. The selection stays.
    pub(super) fn centre_on_next_monument(&mut self) {
        let own = self.own_monuments();
        let Some(current) = button_monument(&own, self.rts.button_monument) else {
            return;
        };
        let there = self
            .monument_cell(current)
            .is_some_and(|c| view_is_at(self.camera.target, c));
        let next = if there {
            super::keys::next_monument(&own, Some(current)).unwrap_or(current)
        } else {
            current
        };
        self.rts.button_monument = Some(next);
        if let Some(cell) = self.monument_cell(next) {
            self.centre_camera_on(cell);
        }
    }

    /// The right click on the large portrait (0x00A47C80, UI-01-346): the view goes to the one thing
    /// the detail view shows. `false` when it shows nothing.
    pub(super) fn centre_on_detail(&mut self) -> bool {
        let cell = if let Some(b) = self.rts.building {
            self.world.buildings.get(b).map(|b| b.cell)
        } else if let Some(m) = self.rts.monument {
            self.monument_cell(m)
        } else if let Some(SelectedObject::Portal(p)) = self.rts.object {
            self.world.portals.get(p).map(|p| p.cell)
        } else if let [one] = self.selection[..] {
            if one == self.hero {
                self.centre_on_hero();
                return true;
            }
            self.figure(one).map(|f| f.cell)
        } else {
            None
        };
        let Some(cell) = cell else {
            return false;
        };
        self.centre_camera_on(cell);
        true
    }

    /// Select a building.
    pub fn select_building(&mut self, building: Option<u16>) {
        if self.rts.building != building {
            self.rts.note.clear();
        }
        self.rts.building = building;
        self.rts.object = None;
        self.rts.monument = None;
        self.rts.placing = None;
        self.close_build_menu();
        if building.is_some() {
            self.select(None);
        }
        self.refresh_rts();
    }

    /// Close the global build menu; a chosen plan and the queued placements stay.
    fn close_build_menu(&mut self) {
        self.rts.build_menu_open = false;
        self.set_build_menu_view();
    }

    /// Put the global build menu back after a **world** click selected a building or a monument
    /// (ours, bqueue21). The menu's own rule is that a click outside it goes on to the HUD or the
    /// world and the menu stays until its button closes it or a plan is chosen
    /// (`ingame/input.rs`); the building and monument windows sit in the bottom bar, clear of the
    /// menu's panel. Selecting from the HUD still closes it (`select_building`'s own rule): the
    /// caller passes whether the menu was open before the selection.
    fn keep_build_menu_open(&mut self, was_open: bool) {
        if was_open && !self.rts.build_menu_open {
            self.rts.build_menu_open = true;
            self.set_build_menu_view();
        }
    }

    /// Whether a plan chosen on the worker's own row is the armed tool.
    fn row_plan_active(&self) -> bool {
        self.rts.placing.is_some() && self.rts.placing_via_worker && self.rts.rally.is_none()
    }

    /// Put the row's plan away and nothing else: the row never changes the global queue
    /// (RTS-01-103).
    fn cancel_row_plan(&mut self) {
        self.rts.placing = None;
        self.rts.placing_via_worker = false;
        self.rts.note.clear();
        self.notice("Placement cancelled");
        self.refresh_rts();
    }

    /// Escape. With a worker-row plan armed it puts only that away; else it cancels the chosen
    /// plan, the menu and the **whole** global queue (RTS-01-104, ours).
    pub fn player_cancel_build(&mut self) {
        if self.row_plan_active() {
            self.cancel_row_plan();
            return;
        }
        self.cancel_build();
    }

    /// Whether a right click in the world belongs to the global queue: plans wait, and neither a
    /// worker-row plan nor the rally tool (whose right click puts it away, 0x00A36C70) is armed.
    pub(super) fn queue_takes_right_click(&self) -> bool {
        !self.rts.build_queue.is_empty() && !self.row_plan_active() && self.rts.rally.is_none()
    }

    /// The right click's cancel (RTS-01-104, ours). A row plan or the rally tool is put away
    /// alone, the queue untouched. While plans wait it takes back the **last** queued one only;
    /// the one that empties the queue also ends the menu's choice, so the next right click is an
    /// order again. With nothing queued it cancels the chosen plan and the menu.
    pub(super) fn player_right_cancel(&mut self) {
        if self.row_plan_active() {
            self.cancel_row_plan();
            return;
        }
        if self.rts.rally.is_some() {
            self.rts.rally = None;
            self.rts.note.clear();
            self.notice("Rally tool put away");
            return;
        }
        if !self.queue_takes_right_click() {
            self.cancel_build();
            return;
        }
        let Some(taken) = self.rts.build_queue.pop_back() else {
            return;
        };
        let waiting = self.rts.build_queue.len();
        if waiting == 0 {
            self.rts.placing = None;
            self.rts.build_menu_open = false;
        }
        let line = format!(
            "{}: queued plan cancelled ({waiting} waiting)",
            self.rts.texts.building(taken.kind)
        );
        self.rts.note = line.clone();
        self.notice(&line);
        self.set_build_menu_view();
        self.refresh_rts();
    }

    /// Put the build tools away and keep the queue: the chosen plan, the menu and the rally
    /// tool. A cutscene's safeguard - the waiting plans outlive it (RTS-01-104, ours).
    pub(super) fn put_away_build_tools(&mut self) {
        let was_building = self.rts.placing.is_some() || self.rts.build_menu_open;
        let was_rally = self.rts.rally.is_some();
        self.rts.placing = None;
        self.rts.placing_via_worker = false;
        self.rts.build_menu_open = false;
        self.rts.rally = None;
        self.rts.note.clear();
        if was_building {
            self.notice("Placement cancelled");
        } else if was_rally {
            self.notice("Rally tool put away");
        }
        self.set_build_menu_view();
    }

    /// Cancel the chosen plan, the whole queue and the menu (Escape without a row plan). The
    /// rally tool is put away with them.
    pub fn cancel_build(&mut self) {
        let was_building = self.rts.placing.is_some()
            || !self.rts.build_queue.is_empty()
            || self.rts.build_menu_open;
        let was_rally = self.rts.rally.is_some();
        self.rts.placing = None;
        self.rts.build_queue.clear();
        self.rts.build_menu_open = false;
        self.rts.rally = None;
        self.rts.note.clear();
        if was_building {
            self.notice("Placement cancelled");
        } else if was_rally {
            self.notice("Rally tool put away");
        }
        self.set_build_menu_view();
    }

    /// The workers a placement sends (`kind` at `cell`): the player's selected workers first (an
    /// explicit pick), then the idle ones **up to the site's worker places** (RTS-01-37; the
    /// owner's rule for the global build menu, UI-01-52).
    ///
    /// The selection is the placement's own pick: the original's build command sends job 17 to
    /// every worker of the player's selection (0x006FBE11). Our menu has none, so it fills with
    /// **idle** workers - but only up to the maximum a site can take: the record's `+0x32`,
    /// stamped at placement with the type's 2029 `MaxWorkers` (0x006D6A80 -> 0x006C8660 ->
    /// 0x006684E0), which the engine's own worker count stops at (0x006C6A80: it adds only while
    /// `count + n <= max`) and which `building_has_free_capacity` (0x006C76D0) reads as
    /// `count < max`. The r64 build took **every** idle worker here, so a hut whose five places
    /// were full kept taking more (the owner: "workers get send to a building under construction
    /// that cannot take more workers, only fill until the maximum amount"). A kind with
    /// `MaxWorkers` 0 - every tower, headquarters and monument-like kind - has no worker places at
    /// all: those sites take the placement's crew, and the continuous top-up keeps adding idle
    /// workers while they rise (the capacity test of 0x006F9CB3 sits behind the complete flag).
    pub(super) fn site_workers(&self, kind: u8, cell: Cell, include_selected: bool) -> Vec<u16> {
        let player = self.player();
        let mut builders = if include_selected {
            self.selected_workers()
        } else {
            Vec::new()
        };
        // The site's places are the whole crew's cap, and the selected workers are idle too (they
        // sit in the pool), so the fill walks the whole ordered pool and stops at the cap instead
        // of truncating the pool first - that would leave the crew one short per selected worker.
        let cap = sf_game::rts::construction::site_room(0, self.world.kind_crew(kind));
        // The hand-over (O5-20, ours): the original sends the whole selection to the one site,
        // none of whom is turned away. A selection bigger than the site's crew keeps that rule
        // only while no other site wants hands; with another unfinished site that has room, or
        // a plan waiting in the queue, the surplus stays idle and the construction top-up
        // sends it on (the next site in index order, the queue's plans as they start).
        if builders.len() > cap
            && (!self.rts.build_queue.is_empty() || self.world.has_open_site(player, None))
        {
            builders.truncate(cap);
        }
        for w in self.world.nearest_idle_workers(player, cell, usize::MAX) {
            if builders.len() >= cap {
                break;
            }
            if !builders.contains(&w) {
                builders.push(w);
            }
        }
        builders
    }

    /// Place `kind` at `cell` with [`Game::site_workers`] (the owner's rule; RTS-01-10's sector
    /// test still applies). An empty list is refused: an unbuilt shell with nobody to build it
    /// is not a placement. `allow_backlog` false is the *shift-queued* plan of
    /// [`Game::start_queued_builds`]: it waits in the queue for a free worker instead of taking
    /// one off another building's crew (RTS-01-37: a busy worker stays on its site; the owner's
    /// queue is ours, UI-01-52).
    ///
    /// The placement is a command like every other world write (MP-01-17): the site, the crew it
    /// takes and the row's mark ([`sf_game::Command::PlaceBuilding`]) are sim state, applied at
    /// the tick's start on every peer. `Ok` means the command went out - the answer
    /// ([`Game::absorb_placed`]) tells whether the world placed it.
    fn place_with_workers(
        &mut self,
        kind: u8,
        cell: Cell,
        angle: u16,
        include_selected: bool,
        allow_backlog: bool,
        what: PlaceWhat,
    ) -> std::result::Result<(), String> {
        let player = self.player();
        // A plan from the worker's own row sends exactly the selection - all of it, and nobody
        // else (0x006FBE11); the menu's crew rules (idle fill, the crew cap, the hand-over) are
        // the global menu's and do not apply to it.
        let selection_only = self.rts.placing_via_worker && include_selected;
        let workers = if selection_only {
            self.selected_workers()
        } else {
            self.site_workers(kind, cell, include_selected)
        };
        // With every idle worker on the site there is no shortfall to plan around; only when the
        // player has nobody idle at all does a busy builder still get the site queued behind its
        // own (RTS-01-37, ours). A shift-queued plan waits for a free worker instead
        // (`allow_backlog` false): no builder is taken off another building's crew.
        let later = if allow_backlog && !selection_only && workers.is_empty() {
            self.world.busy_builders(player, cell, 1, &workers)
        } else {
            Vec::new()
        };
        if workers.is_empty() && later.is_empty() {
            return Err("No idle worker is near the site".into());
        }
        // The window's intent before the command: a single game applies the command inside
        // `Game::queue` and its answer reads this. The count is the crew the site gets, so the
        // selection's non-workers (the hero) do not enter it.
        let crew = u16::try_from(workers.len() + later.len()).unwrap_or(u16::MAX);
        // The build command's list is the player's **selection in its own order**, then the
        // workers the menu adds (0x006FBE11 hands the list 0x006A29E0 returns to the add - whose
        // first figure gives the site its level, hero included - and to job 17, which refuses
        // everyone who is no worker). Before, the list held only `selected_workers`, so a
        // selected hero could never give a site its level (SIM-03).
        let ready = build_list(&self.selection, workers);
        // The build-house tool's accepted order speaks message 103 (`0x00A367D0`): the
        // representative of the command's own figure list (SOUND-01-MSG's work callers test the
        // kind only, not the lone avatar).
        let speaker = super::voices::representative(&self.world, &ready, self.hero);
        self.rts.place_intents.push_back(PlaceIntent {
            what,
            crew,
            speaker,
        });
        self.queue(sf_game::Command::PlaceBuilding {
            player,
            kind,
            cell,
            angle,
            ready,
            later,
            keep_selection: selection_only,
        });
        Ok(())
    }

    /// Queue a placement (a shift left click on the ground while a plan is chosen, UI-01-53): it
    /// starts as soon as the nearest idle workers exist, in the queue's order. The menu stays
    /// open and the plan stays chosen for the next shift click.
    fn queue_build(&mut self, kind: u8, cell: Cell) {
        let angle = self.placing_angle();
        if !self.world.site_free(kind, cell, angle) {
            self.ui_sound(sf_sound::UiCue::BuildHouseFailed);
            let line = refusal_text(
                sf_game::rts::PlaceError::Blocked,
                self.world.site_blocker(kind, cell, angle),
            );
            self.rts.note = line.clone();
            self.notice(&line);
            return;
        }
        if self.overlaps_queued_plan(kind, cell, angle) {
            self.ui_sound(sf_sound::UiCue::BuildHouseFailed);
            let line = "A queued plan already stands there";
            self.rts.note = line.into();
            self.notice(line);
            return;
        }
        // The click is answered here; the plan starts later without a sound of its own.
        self.ui_sound(sf_sound::UiCue::BuildHouseSuccess);
        self.rts
            .build_queue
            .push_back(QueuedBuild { kind, cell, angle });
        // The menu stays open (owner 2026-11-20): a plain placement closes it, a shift
        // placement is the player queueing more.
        let line = format!(
            "{} queued ({} waiting)",
            self.rts.texts.building(kind),
            self.rts.build_queue.len()
        );
        eprintln!(
            "spellforce: {} queued at ({}, {}): {} waiting",
            self.rts.texts.building(kind),
            cell.x,
            cell.y,
            self.rts.build_queue.len()
        );
        self.rts.note = line.clone();
        self.notice(&line);
        self.set_build_menu_view();
    }

    /// Start the queued placements: the front of the queue takes the nearest idle workers, as
    /// many as the building's `MaxWorkers` allows, as soon as they exist; each placement is paid
    /// and stamped when it starts. A site that is blocked by then is dropped with a note; no
    /// worker (or too little stock) stops the queue for now.
    fn start_queued_builds(&mut self) {
        let mut started = 0usize;
        self.prune_queue_sites();
        // A waiting plan that could start (its site is free and its goods are there) gets the
        // next idle worker before any site's top-up does (orders12: a worker coming out of the
        // monument joined an unfinished site's crew in the same tick and the queue never saw it).
        // A plan that cannot start does not hold the top-up back.
        self.world.rts.top_up_hold = self.rts.build_queue.front().is_some_and(|q| {
            self.world.site_free(q.kind, q.cell, q.angle)
                && self
                    .world
                    .can_afford_building(self.player(), q.kind)
                    .is_ok()
        });
        while let Some(q) = self.rts.build_queue.front().copied() {
            if !self.world.site_free(q.kind, q.cell, q.angle) {
                let name = self.rts.texts.building(q.kind);
                self.rts.build_queue.pop_front();
                self.rts.note = format!("{name}: the site is blocked, the queued plan is dropped");
                eprintln!(
                    "spellforce: {name} at ({}, {}): site blocked, dropped",
                    q.cell.x, q.cell.y
                );
                continue;
            }
            // The front's placement is still waiting for the session's answer: its place leaves
            // the queue with that answer, so no second command goes out for it (MP-01-17).
            if self.rts.place_intents.iter().any(|i| i.what.is_queued()) {
                break;
            }
            match self.place_with_workers(q.kind, q.cell, q.angle, false, false, PlaceWhat::Queued)
            {
                Ok(()) => {
                    if self.rts.place_intents.iter().any(|i| i.what.is_queued()) {
                        // A session: the answer arrives with the tick that applies the command.
                        started += 1;
                        break;
                    }
                    if self.rts.build_queue.front() == Some(&q) {
                        // A single game answered inside the send and refused it (the stock, the
                        // crew): the plan waits, as it did when the world was asked directly.
                        self.rts.note =
                            format!("{} queued plan(s) waiting", self.rts.build_queue.len());
                        break;
                    }
                    started += 1;
                }
                Err(_) => {
                    // No idle worker yet: the whole queue waits.
                    self.rts.note =
                        format!("{} queued plan(s) waiting", self.rts.build_queue.len());
                    break;
                }
            }
        }
        if started > 0 {
            self.rts.note = format!("{started} queued plan(s) placed");
        }
        if started > 0 || self.rts.build_menu_open {
            self.set_build_menu_view();
        }
    }

    /// A placement's answer ([`sf_game::Command::PlaceBuilding`]): the note, the missing-deposit
    /// notice, the plan and the build queue follow what the world did. A single game applies the
    /// command inside [`Game::queue`], so this runs on the click itself; a session returns the
    /// answer with the tick that applied the command (MP-01-17).
    pub(super) fn absorb_placed(&mut self, placed: &sf_game::Placement) {
        // Only this window's own placements carry an intent: a peer's answer in the same batch
        // passes by, so the notes stay this player's (MP-01-17).
        let intent = if placed.player == self.player() {
            self.rts.place_intents.pop_front()
        } else {
            None
        };
        let name = self.rts.texts.building(placed.kind);
        match placed.site {
            Ok(index) => {
                // Another player's placement: the world has it, this window has no note to make.
                let Some(intent) = intent else {
                    eprintln!(
                        "spellforce: {name} raised at ({}, {})",
                        placed.cell.x, placed.cell.y
                    );
                    return;
                };
                // The build-house tool's accepted order: its representative answers message 103
                // (0x00A367D0, SOUND-01-MSG). Only the tool's own ground click is that order; a
                // queued plan was started by the window's queue.
                if matches!(intent.what, PlaceWhat::Click { .. }) {
                    self.ui_sound(sf_sound::UiCue::BuildHouseSuccess);
                    if let Some(speaker) = intent.speaker {
                        self.voice_work_order(&[speaker]);
                    }
                }
                if intent.what.is_queued() {
                    eprintln!(
                        "spellforce: {name} placed from the queue at ({}, {}) as building {index}, {} worker(s)",
                        placed.cell.x, placed.cell.y, intent.crew
                    );
                    // The plan's place leaves the queue, and its site joins the queue row.
                    if let Some(front) = self.rts.build_queue.front() {
                        if front.kind == placed.kind && front.cell == placed.cell {
                            self.rts.build_queue.pop_front();
                        }
                    }
                    self.note_queue_site(index);
                    return;
                }
                eprintln!(
                    "spellforce: {name} placed at ({}, {}) as building {index}, {} worker(s)",
                    placed.cell.x, placed.cell.y, intent.crew
                );
                // A gatherer building with no deposit of its kind in the search's reach: the
                // engine places it and its workers idle, silently (0x006F9512 never looks for
                // a deposit, 0x006EF320 then finds nothing). The placement is the one moment
                // the player can still move it, so it says what the mine will find: two
                // playtests read the silent mine as broken and lost their economy to it
                // (pt-free4 F4-10, pt-ood3 D2).
                let shortage = self.world.gather_reach_missing(placed.kind, placed.cell);
                let line = match shortage {
                    Some(resource) => format!(
                        "{name} placed: {} worker(s) assigned - no {} within {} cells, \
                         the workers will stand idle",
                        intent.crew,
                        resource.label(),
                        sf_game::rts::workers::SEARCH_RADIUS
                    ),
                    None => format!("{name} placed: {} worker(s) assigned", intent.crew),
                };
                self.rts.note = line.clone();
                if shortage.is_some() {
                    self.notice(&line);
                }
                // A plain placement puts the plan away and closes the menu; a worker-row shift
                // click keeps its plan armed and places again (UI-01-134).
                if intent.what.keeps_the_plan() {
                    return;
                }
                if self.rts.placing == Some(placed.kind) {
                    self.rts.placing = None;
                    if self.rts.build_menu_open {
                        self.close_build_menu();
                    }
                }
            }
            Err(why) => {
                let Some(intent) = intent else {
                    // Another player's refused placement: nothing of this window's to say.
                    return;
                };
                // A queued plan the world refused waits for the next tick (its place is still the
                // queue's front): no sound, no line - the queue retries by itself.
                if intent.what.is_queued() {
                    return;
                }
                let blocker = self
                    .world
                    .site_blocker(placed.kind, placed.cell, placed.angle);
                let why = refusal_text(why, blocker);
                self.ui_sound(sf_sound::UiCue::BuildHouseFailed);
                eprintln!(
                    "spellforce: {name} not placed at ({}, {}): {why}",
                    placed.cell.x, placed.cell.y
                );
                self.rts.note = why.clone();
                self.notice(&why);
            }
        }
    }

    /// The building whose footprint holds `cell` (the click on a building). A fallen building
    /// (life 0, still in the table until its teardown) is no click target, as
    /// [`World::building_at`] decides.
    pub fn building_at(&self, cell: Cell) -> Option<u16> {
        if let Some(found) = self.cached_building_at(cell) {
            return found;
        }
        let found = self
            .world
            .rts
            .records
            .iter()
            .filter(|(_, r)| r.owner != sf_game::buildings::NO_OWNER && r.health > 0)
            .find(|(_, r)| {
                self.footprint_cells(r.kind, r.angle)
                    .cells
                    .iter()
                    .any(|(dx, dy, _)| {
                        i32::from(r.cell.x) + dx == i32::from(cell.x)
                            && i32::from(r.cell.y) + dy == i32::from(cell.y)
                    })
            })
            .map(|(i, _)| *i);
        self.store_building_at(cell, found);
        found
    }

    /// The building **drawn under the pointer**, whatever its owner: a tall model stands above
    /// its footprint, so the bare ground pick lands behind the building. The left click and the
    /// placement already take the model's building this way; the right click did not, so a worker
    /// order onto a finished hut fell through to a walk and the hut stayed empty (pt-free6 F6-14).
    /// The engine's own cursor pick is unread; ours is the same screen pick as the left click's.
    fn building_under_pointer(&self) -> Option<u16> {
        let at = self.cursor?;
        self.building_under(at, self.viewport)
    }

    /// How far a map object's drawn model rises above its ground: the top vertex of the scene mesh
    /// the renderer made for it (`object {kind} at x,y`), the same read [`Self::building_height`]
    /// makes for a building; the chunk-2050 `Height` and then a cell and a half when the scene has
    /// no node for it (headless, no art).
    pub(super) fn object_model_height(&self, kind: u16, cell: Cell) -> f32 {
        let label = sf_render::objects::object_label(kind, cell);
        if let Some(h) = self
            .live
            .scene
            .nodes
            .iter()
            .find(|n| n.label == label)
            .and_then(|n| self.live.scene.meshes.get(n.mesh))
            .map(|m| {
                m.vertices
                    .iter()
                    .map(|v| v.position[1])
                    .fold(0.0f32, f32::max)
            })
            .filter(|h| *h > 0.0)
        {
            return h;
        }
        let table = self.world.object_shape_height(kind);
        if table > 0.0 {
            return table;
        }
        1.5 * sf_render::std_camera::CELL_SIZE
    }

    /// The screen box of a map object's drawn model: the cells it draws on the ground, at the
    /// ground's height and at the model's top, projected - the pick [`Self::building_under`] uses
    /// for a building. The distance of the box's centre to the pointer, when the pointer is inside.
    fn object_box_hit(
        &self,
        at: (f32, f32),
        viewport: (u32, u32),
        cells: &[Cell],
        height: f32,
    ) -> Option<f32> {
        let (mut lo, mut hi) = ((f32::MAX, f32::MAX), (f32::MIN, f32::MIN));
        let mut seen = false;
        for cell in cells {
            let ground =
                f32::from(self.world.grid.height(*cell)) * sf_render::std_camera::HEIGHT_UNIT;
            let x = f32::from(cell.x) * sf_render::std_camera::CELL_SIZE;
            let y = f32::from(cell.y) * sf_render::std_camera::CELL_SIZE;
            // A cell is a square, not a point: an object on one cell (a bindstone has no
            // outline, `World::object_cells`) would otherwise project to a vertical line that
            // no pointer can be inside, and the stone could not be clicked at all.
            let half = 0.5 * sf_render::std_camera::CELL_SIZE;
            for (dx, dy) in [(-half, -half), (half, -half), (-half, half), (half, half)] {
                for z in [ground, ground + height] {
                    let p = sf_render::math::Vec3::new(x + dx, y + dy, z);
                    if let Some((px, py)) = self.view.project(p, viewport.0, viewport.1) {
                        lo = (lo.0.min(px), lo.1.min(py));
                        hi = (hi.0.max(px), hi.1.max(py));
                        seen = true;
                    }
                }
            }
        }
        if !seen || at.0 < lo.0 || at.0 > hi.0 || at.1 < lo.1 || at.1 > hi.1 {
            return None;
        }
        let centre = ((lo.0 + hi.0) / 2.0, (lo.1 + hi.1) / 2.0);
        Some((centre.0 - at.0).hypot(centre.1 - at.1))
    }

    /// The stone (a monument or a bindstone) whose **drawn model** is under the pointer: its
    /// outline cells (2050/2057, `World::object_cells`) lifted by its model's height. A click that
    /// never moved the pointer (an injected one) keeps the six-cell radius around `cell`
    /// (`RtsState::monument_at`), which is ours (INPUT-01-31): the radius is not a model.
    pub(super) fn stone_under(&self, cell: Cell) -> Option<u16> {
        let Some(at) = self.cursor else {
            return self.world.rts.monument_at(cell);
        };
        let viewport = self.viewport;
        let mut best: Option<(f32, u16)> = None;
        for (id, m) in &self.world.rts.monuments {
            let cells = self.world.object_cells(m.kind, m.cell, m.angle);
            let height = self.object_model_height(m.kind, m.cell);
            if let Some(d) = self.object_box_hit(at, viewport, &cells, height) {
                if best.is_none_or(|(bd, _)| d < bd) {
                    best = Some((d, *id));
                }
            }
        }
        best.map(|(_, id)| id)
    }

    /// The portal whose **drawn model** is under the pointer, else the portal whose ring holds the
    /// clicked cell (`Game::portal_near` - the object's select ring, 0x00887F30 - also the answer
    /// for an injected click that never moved the pointer).
    pub(super) fn portal_under(&self, cell: Cell) -> Option<usize> {
        let Some(at) = self.cursor else {
            return self.portal_near(cell);
        };
        let viewport = self.viewport;
        let mut best: Option<(f32, usize)> = None;
        for (index, portal) in self.world.portals.iter().enumerate() {
            let angle = self
                .world
                .map_objects
                .at(portal.cell)
                .filter(|o| o.kind == sf_game::objects::PORTAL_OBJECT)
                .map_or(0, |o| o.angle);
            let cells =
                self.world
                    .object_cells(sf_game::objects::PORTAL_OBJECT, portal.cell, angle);
            let height = self.object_model_height(sf_game::objects::PORTAL_OBJECT, portal.cell);
            if let Some(d) = self.object_box_hit(at, viewport, &cells, height) {
                if best.is_none_or(|(bd, _)| d < bd) {
                    best = Some((d, index));
                }
            }
        }
        // O5-32 (REGRESSION of 5f534c9db, rtsfix8-final, which made the drawn model the only hit):
        // the portal's drawn ring is the click area (owner's rule r68), the model is the better
        // answer where it is under the pointer, so a click on the ground inside the circle but off
        // the model still picks the portal.
        best.map(|(_, i)| i).or_else(|| self.portal_near(cell))
    }

    /// The gatherable object on or next to `cell`.
    pub(super) fn resource_at(&self, cell: Cell) -> Option<u16> {
        if let Some(found) = self.cached_resource(cell) {
            return found;
        }
        let found = self
            .world
            .rts
            .objects
            .resources
            .iter()
            .map(|(id, o)| (sf_game::path::heuristic(o.cell, cell), *id))
            .filter(|(d, _)| *d <= 1)
            .min()
            .map(|(_, id)| id);
        self.store_resource(cell, found);
        found
    }

    /// A selected object's kind and cell (for its ring).
    pub(super) fn object_kind_cell(&self, object: SelectedObject) -> Option<(u16, Cell)> {
        match object {
            SelectedObject::Resource(id) => self
                .world
                .rts
                .objects
                .resources
                .get(&id)
                .map(|o| (o.kind, o.cell)),
            SelectedObject::Portal(i) => self
                .world
                .portals
                .get(i)
                .map(|p| (sf_game::objects::PORTAL_OBJECT, p.cell)),
        }
    }

    /// The portal nearest to a ground cell, within its select size (r63, item 14).
    ///
    /// The original picks an object within its **select size**, read through the object's virtual
    /// `+0x2C` by the mouse-over ring (`0x00887F30`, radius `max(1, select_size) * 0.5` world
    /// units; UI-01-43). A world portal is object `0x30A` and `sf_render::objects::select_size`
    /// gives it 8.0, so 4.0 world units - about 2.9 cells at `std_camera::CELL_SIZE` 1.4. Picking
    /// only the portal's own ground cell made it almost unselectable.
    pub(super) fn portal_near(&self, cell: Cell) -> Option<usize> {
        self.world
            .portal_near(cell, PORTAL_PICK_RADIUS / sf_render::std_camera::CELL_SIZE)
    }

    /// The resource deposit or portal under the pointer, when no figure is (the object ring
    /// follows the pointer, as the original's mouse-over effect does).
    pub(super) fn hovered_object(&self, viewport: (u32, u32)) -> Option<SelectedObject> {
        if self.hover.is_some() || self.right.is_some() || self.middle_down || self.in_cutscene() {
            return None;
        }
        if self.ui.as_ref().is_some_and(|ui| ui.pointer_over_ui()) {
            return None;
        }
        let cell = self.cell_under(self.cursor?, viewport)?;
        if !self.cloak_shows_object(cell) {
            return None;
        }
        if let Some(id) = self.resource_at(cell) {
            return Some(SelectedObject::Resource(id));
        }
        self.portal_near(cell).map(SelectedObject::Portal)
    }

    /// Where a ground cell is drawn in the window (the smoke's clicks on a monument or building).
    pub fn screen_of_cell(&self, cell: Cell, viewport: (u32, u32)) -> Option<(f32, f32)> {
        let (x, y, z) = sf_render::interpolated_position(&self.live.heights, cell, cell, 1.0);
        self.view
            .project(sf_render::math::Vec3::new(x, y, z), viewport.0, viewport.1)
    }

    /// The selected monument and building (the smoke checks the click path with it).
    pub fn rts_selected(&self) -> (Option<u16>, Option<u16>) {
        (self.rts.monument, self.rts.building)
    }

    /// The building type a chosen plan waits to place (the scenario harness reads it).
    pub fn rts_placing(&self) -> Option<u8> {
        self.rts.placing
    }

    /// Start the fixed-step clock afresh (the shell, when the game becomes the running one).
    pub fn restart_clock(&mut self) {
        self.last = std::time::Instant::now();
        self.fixed = super::FixedStep::new(super::TICK, super::MAX_LAG);
    }

    /// Bring the panel up to date now (captures).
    pub fn refresh_rts(&mut self) {
        let view = self.with_building_portrait(self.rts_view());
        let slots = self.worker_slots();
        if let Some(ui) = self.ui.as_mut() {
            ui.set_rts_view(view);
            ui.set_worker_slots(slots);
        }
    }

    /// A live worker figure of a race the player manages: the plain kind 2 and every work-place
    /// kind (RTS-01-07), including the production workers 22/30 whose job keeps them inside.
    fn is_labourer(&self, i: u16) -> bool {
        self.figure(i).is_some_and(|f| {
            f.unit_id == 0
                && !f.is_free()
                && !f.has_flag(sf_game::figure::figure_flags::DEAD)
                && (self.world.is_worker(i) || matches!(f.job.task, 22 | 30))
        })
    }

    /// The race quick-access slots (UI-01-51, owner's seventh playtest): one per race with a
    /// live worker of the player, in the original row's right-to-left order (slot 5 human,
    /// 0 dark elf). The button carries the race's available (unassigned) workers and, while a
    /// selection runs, how many of that race's workers it holds (`CUiMain`'s two labels,
    /// 0x009E5380 and 0x009F19B0).
    pub fn worker_slots(&self) -> [Option<sf_ui::hud::WorkerSlot>; sf_ui::hud::WORKER_SLOTS] {
        let player = self.player();
        let mut slots = [None; sf_ui::hud::WORKER_SLOTS];
        for race in 1..=6u8 {
            let (mut total, mut available, mut selected) = (0u16, 0u16, 0u16);
            for (i, f) in self.figures() {
                // A faction's workers share its engine race's place on the row (FACTION-01,
                // ours: the row has the engine's six places).
                if f.owner != player
                    || self.world.engine_race(f.race) != race
                    || !self.is_labourer(i)
                {
                    continue;
                }
                total = total.saturating_add(1);
                // The label counts the engine's idle workers per race (0x00966B7E, UI-01-56):
                // plain workers (kind 2) standing in an idle job - not every worker without a
                // workplace, which also counted one walking to a site or a building.
                if self.is_idle_worker(i, f) {
                    available = available.saturating_add(1);
                }
                // The selected label counts figures of the plain worker kind only (0x009E5380:
                // kind 0x006C4DD0 == 2); a selected artisan is not counted (r66).
                if self.selection.contains(&i) && f.job.task == sf_game::rts::task::WORKER {
                    selected = selected.saturating_add(1);
                }
            }
            if total == 0 {
                continue;
            }
            let slot = sf_ui::hud::WORKER_SLOT_RACES
                .iter()
                .position(|r| *r == race);
            if let Some(at) = slot.and_then(|s| slots.get_mut(s)) {
                *at = Some(sf_ui::hud::WorkerSlot {
                    race,
                    available,
                    selected,
                });
            }
        }
        slots
    }

    /// Whether a figure is an idle worker, the engine's own test (0x00966B7E, the table behind
    /// the race buttons' number, UI-01-56): a plain worker (kind 2, not an artisan that took up a
    /// trade) whose current job is a standing-about one - nothing (1), step aside (2), warrior
    /// nothing (42), pet idle (106) or check-battle sleep (140; 0x006E3A90) - alive. The
    /// engine asks nothing about a workplace: a worker with a trade is in its trade's job, and
    /// one walking to a site or building is in a walk job, so neither counts. The race button's
    /// label and its selection share this one test.
    fn is_idle_worker(&self, i: u16, f: &sf_game::Figure) -> bool {
        const IDLE_JOBS: [u16; 5] = [
            sf_game::JobId::NOTHING.0,
            sf_game::collision::STEP_ASIDE.0,
            sf_game::JobId::WARRIOR_NOTHING.0,
            sf_game::JobId::PET_IDLE.0,
            sf_game::JobId::CHECK_BATTLE_SLEEP.0,
        ];
        f.job.task == sf_game::rts::task::WORKER
            && IDLE_JOBS.contains(&f.job.id.0)
            && !f.has_flag(sf_game::figure::figure_flags::DEAD)
            && self.world.is_worker(i)
    }

    /// The player's available workers of `race`, by slot (RTS-01-10's idle worker): no workplace,
    /// walking nowhere, not waiting inside a monument.
    fn available_workers(&self, race: u8) -> Vec<u16> {
        let player = self.player();
        let mut out: Vec<u16> = self
            .world
            .figures()
            .filter(|(i, f)| {
                f.owner == player
                    && (f.race == race || self.world.engine_race(f.race) == race)
                    && self.is_idle_worker(*i, f)
            })
            .map(|(i, _)| i)
            .collect();
        out.sort_unstable();
        out
    }

    /// Select the next available (unassigned, idle) worker of `race` (the race button's plain
    /// click, `0x009F1B60`; text 4358). It is *added* only to a selection that is wholly plain
    /// workers of that race (`0x00A29340`: every entry kind 2, idle unless Alt is held, of the
    /// race); any other selection - the avatar's, say - is **replaced** by it
    /// (UI-01-311). With no further idle worker nothing changes. "Available" is the
    /// placement rule's idle worker (RTS-01-10): no workplace, walking nowhere, not waiting
    /// inside a monument — the owner's "the portrait also selects non-idle" was the old
    /// labourer filter, which took the inside-the-monument production tasks (22/30) too.
    pub fn select_next_worker(&mut self, race: u8) {
        let Some(next) = self
            .available_workers(race)
            .into_iter()
            .find(|c| !self.selection.contains(c))
        else {
            return;
        };
        let mut selection = if self.extends_workers_of(race) {
            self.selection.clone()
        } else {
            Vec::new()
        };
        selection.push(next);
        self.select_many(selection);
    }

    /// Whether the race button's plain click adds to the selection (`0x00A29340`): it is not
    /// empty and every entry is a plain worker of `race`, standing idle unless Alt is held.
    fn extends_workers_of(&self, race: u8) -> bool {
        let any_job = self.held.is(sf_render::LiveKey::Alt);
        !self.selection.is_empty()
            && self.selection.iter().all(|&i| {
                self.figure(i).is_some_and(|f| {
                    f.job.task == sf_game::rts::task::WORKER
                        && (f.race == race || self.world.engine_race(f.race) == race)
                        && (any_job || self.is_idle_worker(i, f))
                })
            })
    }

    /// Ctrl + a click on the race button (`0x009F1B60`): the selection is cleared and takes
    /// **every** available (unassigned, idle) worker of `race` (UI-01-311). Uses the
    /// same "available" filter as [`Game::select_next_worker`] (RTS-01-10's idle worker).
    /// The Army button of a mod UI (ours, `UI-MOD-17`; the original HUD has no such control):
    /// the selection becomes every live unit of the player - a figure with a unit id - that is
    /// neither a worker nor a hero nor the avatar. With no such unit nothing changes.
    pub fn select_army(&mut self) {
        let player = self.player();
        let army: Vec<u16> = self
            .world
            .figures()
            .filter(|(i, f)| {
                f.owner == player
                    && f.unit_id != 0
                    && *i != self.hero
                    && !f.is_free()
                    && !f.has_flag(sf_game::figure::figure_flags::DEAD)
                    && f.job.task != sf_game::rts::task::WORKER
                    && f.job.task != sf_game::heroes::KIND_HERO
                    && f.job.task != sf_game::figure::KIND_AVATAR
                    && !self.world.is_worker(*i)
            })
            .map(|(i, _)| i)
            .collect();
        eprintln!("spellforce: army button: {} units", army.len());
        if !army.is_empty() {
            self.select_many(army);
        }
    }

    pub fn select_all_workers(&mut self, race: u8) {
        let candidates = self.available_workers(race);
        if candidates.is_empty() {
            // Nothing found at all: UI sample 2 (0x009F1B60's Ctrl arm).
            self.ui_sound(sf_sound::UiCue::Error);
            return;
        }
        self.select_many(candidates);
    }

    /// The player's workers of `race` the race button's search may take: the idle ones, or with
    /// Alt held any worker of the race (`0x0096764F`'s `idle_only` = Alt not held), by slot.
    fn race_workers(&self, race: u8) -> Vec<u16> {
        if !self.held.is(sf_render::LiveKey::Alt) {
            return self.available_workers(race);
        }
        let player = self.player();
        let mut out: Vec<u16> = self
            .world
            .figures()
            .filter(|(i, f)| {
                f.owner == player
                    && (f.race == race || self.world.engine_race(f.race) == race)
                    && f.job.task == sf_game::rts::task::WORKER
                    && !f.has_flag(sf_game::figure::figure_flags::DEAD)
                    && self.world.is_worker(*i)
            })
            .map(|(i, _)| i)
            .collect();
        out.sort_unstable();
        out
    }

    /// Shift (+ Ctrl) on a race button (`0x009F1B60`'s race arm, UI-01-311 round 2): a selection
    /// of another owner is refused; Shift **adds** one more worker of the race to whatever the
    /// selection holds (not a toggle, and the kept selection need not be workers), Ctrl+Shift
    /// adds them until none is left or the selection holds 100. No worker found, or the selection
    /// already full, answers with UI sample 2.
    pub fn add_race_workers(&mut self, race: u8, all: bool) {
        /// The selection's cap (`0x00A277C0` adds at most 100).
        const MOST: usize = 100;
        if !self.selection.is_empty() && !self.selection_is_ours() {
            self.ui_sound(sf_sound::UiCue::Error);
            return;
        }
        let mut selection = self.selection.clone();
        let before = selection.len();
        for worker in self.race_workers(race) {
            if selection.len() >= MOST {
                break;
            }
            if !selection.contains(&worker) {
                selection.push(worker);
                if !all {
                    break;
                }
            }
        }
        if selection.len() == before {
            self.ui_sound(sf_sound::UiCue::Error);
            return;
        }
        self.select_many(selection);
    }

    /// Each tick: a pending claim is made once the hero is close enough; the panel follows the
    /// world; buildings placed since get drawn.
    pub(super) fn rts_tick(&mut self) {
        let work = crate::perf_probe::profiling().then(|| PlacementWork::take(self));
        let drawn = self.rts.drawn.len();
        self.rts_tick_inner();
        if let Some(before) = work {
            // The tick that drew a building placed in play.
            if self.rts.drawn.len() > drawn {
                before.report(self);
            }
        }
    }

    fn rts_tick_inner(&mut self) {
        if let Some(object) = self.rts.pending_claim.filter(|o| self.is_bindstone(*o)) {
            // The walk to a bindstone ends in its Bind, within the button's own reach.
            if self.bindstone_in_reach(object) {
                self.bind_to(object);
            } else if !self.hero_walks_to(self.rts.claim_spot) {
                self.rts.pending_claim = None;
                self.rts.claim_spot = None;
            }
        } else if let Some(object) = self.rts.pending_claim {
            let player = self.player();
            // The claim is a command; a refusal comes back with the answers (the note and the
            // walk's arrival test are the window's).
            self.queue(sf_game::Command::ClaimMonument { player, object });
        }
        self.start_queued_builds();
        self.ensure_plan_ghosts();
        self.sync_plan_marks();
        crate::perf_probe::lap("rts_start_builds");
        // The plans the player can click, built in the background ahead of the click.
        self.pump_plan_warm();
        crate::perf_probe::lap("rts_warm_plans");
        self.draw_new_buildings();
        crate::perf_probe::lap("rts_draw_new_buildings");
        self.hide_fallen_buildings();
        crate::perf_probe::lap("rts_hide_fallen");
        self.cut_wanted_parts(false);
        self.place_construction();
        crate::perf_probe::lap("rts_place_construction");
        self.sync_rts_view();
    }

    /// What the RTS panel and the race quick-access row show from the world (PERF-01-R27-perf240-1):
    /// the working buildings' ages for their animated bodies, the RTS view (a monument's or a
    /// building's panel), the workers' names, the race slots and their counts, and the building
    /// portraits that came back to the worker. Pure preparation of the UI's model from the world's
    /// state; called every tick by [`Game::rts_tick`], and once in the load before the HUD's warm
    /// paint ([`Game::warm_first_hud`]) so the first tick finds every value unchanged.
    pub(super) fn sync_rts_view(&mut self) {
        // An animated building body moves only while its own building works (RENDER-01-31,
        // 0x0089D5D0's WORKING bit).
        let tick = self.world.tick;
        let working: Vec<(Cell, f32)> = self
            .world
            .rts
            .records
            .iter()
            .filter(|(_, r)| r.flags & sf_game::rts::construction::building_flags::WORKING != 0)
            .map(|(id, r)| {
                // The work's age: `(step - key 0x25) / 10` s (0x0089D330).
                let start = u64::from(self.world.building_data(*id).anim_start);
                let age = tick.saturating_sub(start) as f32 / sf_game::TICKS_PER_SECOND as f32;
                (r.cell, age)
            })
            .collect();
        self.live.working_cells = working;
        let view = self.with_building_portrait(self.rts_view());
        let worker_names = self.worker_names();
        let slots = self.worker_slots();
        if let Some(ui) = self.ui.as_mut() {
            if !worker_names.is_empty() {
                ui.set_worker_names(worker_names);
            }
            ui.set_rts_view(view);
            ui.set_worker_slots(slots);
        }
    }

    /// What each race's workers are called: the name of the unit item of the creature the
    /// race's worker rune makes (a worker has no unit row of its own).
    fn worker_names(&self) -> BTreeMap<u8, String> {
        let Some(catalog) = self.world.rts.catalog.as_ref() else {
            return BTreeMap::new();
        };
        (1..=8u8)
            .filter_map(|race| {
                let name = self
                    .rts
                    .texts
                    .creature_name
                    .get(&catalog.worker_creature(race))?;
                Some((race, name.clone()))
            })
            .collect()
    }

    /// Put the buildings placed after the scene was built into the scene: body, ground decal
    /// and scaffold (RTS-01-22).
    pub(super) fn draw_new_buildings(&mut self) {
        // A building table slot is reused once its building is gone (the placement takes the
        // first free index), so an index that lost its record or owner is no longer "drawn":
        // else the next building on it would never get a body.
        prune_drawn(&mut self.rts.drawn, &self.world.rts.records);
        let fresh: Vec<(u16, sf_game::rts::BuildingRecord)> = self
            .world
            .rts
            .records
            .iter()
            .filter(|(i, r)| r.owner != 0 && !self.rts.drawn.contains(i))
            .map(|(i, r)| (*i, r.clone()))
            .collect();
        if fresh.is_empty() {
            return;
        }
        let Some((art, _)) = self.figure_art.as_ref() else {
            self.rts.drawn.extend(fresh.iter().map(|(i, _)| *i));
            return;
        };
        let c = &mut self.rts.construction;
        crate::perf_probe::lap("dnb_collect");
        let library = c
            .library
            .get_or_insert_with(|| sf_render::objects::ObjectLibrary::load(art));
        crate::perf_probe::lap("dnb_library");
        // A load's batch of buildings (a save's): their animated bodies are read side by side.
        let kinds: Vec<u8> = fresh.iter().map(|(_, r)| r.kind).collect();
        c.cache.load_anim_models(art, library, &kinds);
        // A building that changed hands is drawn already: as the map's own from the load on, or
        // by the construction its last owner had. That drawable goes, or two stand in one place.
        let taken: BTreeSet<String> = fresh
            .iter()
            .map(|(_, r)| format!("building {} at {},{}", r.kind, r.cell.x, r.cell.y))
            .collect();
        let stale: Vec<usize> = fresh
            .iter()
            .filter_map(|(i, _)| c.nodes.remove(i))
            .flat_map(|n| [n.body, n.decal, n.frame])
            .flatten()
            .chain(
                self.live
                    .scene
                    .nodes
                    .iter()
                    .enumerate()
                    .filter(|(_, n)| taken.contains(&n.label))
                    .map(|(i, _)| i),
            )
            .collect();
        for n in stale {
            if let Some(node) = self.live.scene.nodes.get_mut(n) {
                node.label = "building gone".into();
                node.transform = sf_render::hidden_transform();
            }
            if let Some(t) = self.live.base_transforms.get_mut(n) {
                *t = sf_render::hidden_transform();
            }
        }
        for (index, r) in &fresh {
            let nodes = sf_render::objects::add_building(
                &self.world,
                art,
                library,
                &mut c.cache,
                r.kind,
                r.cell,
                r.angle,
                &mut self.live.scene,
                &mut self.live.base_transforms,
            );
            c.nodes.insert(*index, nodes);
        }
        self.rts.drawn.extend(fresh.iter().map(|(i, _)| *i));
        crate::perf_probe::lap("dnb_add_building");
        // A building kind with a moving part (RENDER-01-31) was built as a looped model by
        // `add_building`; the scene poses its shared mesh once a frame.
        let anims = c.cache.take_building_anims();
        if !anims.is_empty() {
            self.live.add_object_anims(anims);
        }
        // The engine flattens a placed building's footprint to its mean height when it stamps it
        // (0x006D6FB0); the drawn ground has to follow, or the building stands in a slope.
        for (_, r) in &fresh {
            let cells = self.ground_of_building(r.kind, r.cell, r.angle);
            if !cells.is_empty() {
                let updates = self.live.patch_terrain(&self.world, &cells);
                self.terrain_patches.extend(updates);
                self.traces.ground_moved(&cells);
            }
        }
        crate::perf_probe::lap("dnb_patch_terrain");
        self.scene_changed = Some(self.sim_tick());
        self.place_construction();
    }

    /// Draw a completed building of an install type the map does not place (the scenario's
    /// `setup scenery_building`): the same node build the RTS placement uses, so a kind with a
    /// moving part is posed (RENDER-01-31).
    pub fn draw_scenery_building(&mut self, kind: u8, cell: Cell, angle: u16) {
        let Some((art, _)) = self.figure_art.as_ref() else {
            return;
        };
        let library = self
            .rts
            .construction
            .library
            .get_or_insert_with(|| sf_render::objects::ObjectLibrary::load(art));
        let placement = sf_render::objects::Placement {
            kind: sf_render::objects::PlacedKind::Building(kind),
            cell,
            angle,
            adorn: None,
        };
        let report = sf_render::objects::add_objects(
            &self.world,
            art,
            library,
            &[placement],
            &mut self.live.scene,
            &mut self.live.base_transforms,
        );
        if !report.animated.is_empty() {
            self.live.add_object_anims(report.animated);
        }
    }

    /// The scene nodes of buildings that fell under attack (RTS-01-32). The engine sinks the
    /// mesh over the 60-tick window (0x0089D5D0 + 0x0089D4B0): the fraction `2 t / 60 - 1`
    /// (t the ticks left) drops the body by `height * (1 - fraction)` - twice its height over
    /// the window, linear, fully hidden at halfway - and the node goes at the teardown. A
    /// building placed in play is drawn by `place_construction`; this covers the map's own
    /// buildings, found by their node label.
    fn hide_fallen_buildings(&mut self) {
        let now = self.sim_tick();
        let falling: Vec<(u16, u64)> = self
            .world
            .rts
            .falling
            .iter()
            .map(|(b, at)| (*b, *at))
            .collect();
        for (index, teardown) in falling {
            let (kind, cell) = match self.world.rts.records.get(&index) {
                Some(r) => (r.kind, r.cell),
                // Already torn down: the label was kept from an earlier frame.
                None => match self.rts.fallen_hidden.get(&index) {
                    Some((k, c)) => (*k, *c),
                    None => continue,
                },
            };
            self.rts.fallen_hidden.insert(index, (kind, cell));
            let label = format!("building {kind} at {},{}", cell.x, cell.y);
            let fall = teardown.saturating_sub(sf_game::rts::assault::TEARDOWN_DELAY);
            let elapsed = now.saturating_sub(fall);
            // The engine's fraction (t the ticks left): 2t/60 - 1; 1 at the fall, 0 halfway.
            let fraction =
                1.0 - 2.0 * (elapsed.min(sf_game::rts::assault::TEARDOWN_DELAY) as f32 / 60.0);
            for n in 0..self.live.scene.nodes.len() {
                if self
                    .live
                    .scene
                    .nodes
                    .get(n)
                    .is_some_and(|n| n.label == label)
                {
                    let Some(t) = self.live.base_transforms.get_mut(n) else {
                        continue;
                    };
                    // The pieces setting (DESTRUCT-01): the debris actor takes over at the
                    // fall, so the body hides at once instead of sinking; `classic` keeps
                    // the engine's sink below, byte identical.
                    if sf_render::collapse::pieces() && self.live.collapse.drawn(index) {
                        *t = sf_render::hidden_transform();
                        continue;
                    }
                    if elapsed >= sf_game::rts::assault::TEARDOWN_DELAY {
                        *t = sf_render::hidden_transform();
                        continue;
                    }
                    let height = self
                        .live
                        .scene
                        .nodes
                        .get(n)
                        .and_then(|node| sf_render::scene::solid_of_node(&self.live.scene, node))
                        .map(|solid| solid.height)
                        .unwrap_or(0.0);
                    if sf_render::collapse::pieces() && elapsed > 0 {
                        self.rts.sunk_before_debris += 1;
                    }
                    *t = sf_render::objects::construction_transform(*t, height, fraction);
                }
            }
        }
    }

    /// Each tick: every building placed in play stands as its construction has got: the body
    /// risen by its work done, the scaffold up while work is left (0x0089D5D0, RTS-01-22).
    pub(super) fn place_construction(&mut self) {
        let parts = self.place_parts();
        for (index, nodes) in &self.rts.construction.nodes {
            let Some(r) = self.world.rts.records.get(index) else {
                continue;
            };
            // The record of a fallen building keeps its owner and its row until the teardown
            // (0x006DAA30, RTS-01-105); the life word is the fall's marker.
            let gone = r.health == 0;
            let fraction = sf_render::objects::construction_fraction(r.build_up, r.build_max);
            let building = !r.is_complete() && r.build_up > 0;
            // A fallen building sinks over the teardown window before the teardown hides it
            // (0x0089D5D0 + 0x0089D4B0: the fraction 2t/60 - 1, t the ticks left; worldfx-r47) -
            // not the pop-out the gone branch used to do. The pieces setting (DESTRUCT-01)
            // hides the body at the fall instead (its debris actor stands in): no sink.
            let sink = if gone
                && !(sf_render::collapse::pieces() && self.live.collapse.drawn(*index))
            {
                self.world.rts.falling.get(index).map(|teardown| {
                    let fall = teardown.saturating_sub(sf_game::rts::assault::TEARDOWN_DELAY);
                    let elapsed = self.sim_tick().saturating_sub(fall);
                    1.0 - 2.0 * (elapsed.min(sf_game::rts::assault::TEARDOWN_DELAY) as f32 / 60.0)
                })
            } else {
                None
            };
            if sink.is_some_and(|f| f < 1.0) && sf_render::collapse::pieces() {
                self.rts.sunk_before_debris += 1;
            }
            let body = match sink {
                // Drawn in parts, standing or fallen: the parts' own node stands in for the body.
                _ if parts.contains(index) => {
                    let sunk = sf_render::objects::construction_transform(
                        nodes.base,
                        nodes.height,
                        sink.unwrap_or(1.0),
                    );
                    self.live
                        .buildup
                        .set_transform(&mut self.live.base_transforms, *index, sunk);
                    sf_render::hidden_transform()
                }
                Some(fraction) => {
                    sf_render::objects::construction_transform(nodes.base, nodes.height, fraction)
                }
                None if gone => sf_render::hidden_transform(),
                None => {
                    sf_render::objects::construction_transform(nodes.base, nodes.height, fraction)
                }
            };
            // The scaffold stands until the last part lies (DESTRUCT-01-BUILDUP).
            let frame = if (building || parts.contains(index)) && !gone {
                nodes.base
            } else {
                sf_render::hidden_transform()
            };
            for (node, t) in [
                (nodes.body, body),
                (nodes.frame, frame),
                // The ground decal goes with the building (render-r64 item 3, the owner's 11-14
                // report: on destruction the building's decals disappear); round 62 had kept it.
                (
                    nodes.decal,
                    if gone {
                        sf_render::hidden_transform()
                    } else {
                        nodes.base
                    },
                ),
            ] {
                if let Some(slot) = node.and_then(|n| self.live.base_transforms.get_mut(n)) {
                    *slot = t;
                }
            }
        }
    }

    /// The buildings drawn in parts this tick (DESTRUCT-01-BUILDUP): each site of a prototype kind
    /// gets the parts its work has earned; a site that fell hands what stood of it to the
    /// collapse, or sinks with it in the classic fall.
    fn place_parts(&mut self) -> BTreeSet<u16> {
        let mut drawn = BTreeSet::new();
        let live = &mut self.live;
        for (kind, mesh, node) in live.collapse.take_returned() {
            live.buildup.give_back(&mut live.scene, kind, mesh, node);
        }
        let on = sf_render::buildup::parts();
        let now = sf_render::buildup::sim_seconds(self.world.tick, 0.0);
        let mut grew = false;
        let mut alive = BTreeSet::new();
        for (index, nodes) in &self.rts.construction.nodes {
            let Some(r) = self.world.rts.records.get(index) else {
                continue;
            };
            if r.health == 0 {
                if !self.world.rts.falling.contains_key(index) {
                    continue;
                }
                if sf_render::collapse::pieces() {
                    if let Some(fallen) = live.buildup.take_fallen(*index) {
                        live.collapse
                            .take_over(&live.scene, &self.world, *index, fallen);
                    }
                }
                if live.buildup.draws(*index) || live.collapse.drawn(*index) {
                    alive.insert(*index);
                    drawn.insert(*index);
                }
                continue;
            }
            let Some(body) = nodes.body.filter(|_| on) else {
                continue;
            };
            alive.insert(*index);
            let (shown, added) = live.buildup.site(
                &mut live.scene,
                &mut live.base_transforms,
                &sf_render::buildup::SiteState {
                    id: *index,
                    kind: r.kind,
                    base: nodes.base,
                    body,
                    progress: sf_render::buildup::progress(r.build_up, r.build_max),
                },
                now,
            );
            grew |= added;
            if shown {
                drawn.insert(*index);
            }
        }
        live.buildup
            .retain(&mut live.scene, &mut live.base_transforms, |id| {
                alive.contains(&id)
            });
        if grew {
            self.scene_changed = Some(self.sim_tick());
        }
        drawn
    }

    /// Where a building placed in play stands (renderer axes; a scenario's close view aims at it).
    pub fn construction_at(&self, index: u16) -> Option<[f32; 3]> {
        let t = self.rts.construction.nodes.get(&index)?.base.0[3];
        Some([t[0], t[1], t[2]])
    }

    /// The sites drawn in parts: `(building, parts that have come, parts in all, parts on their
    /// way)` (scenario probe).
    pub fn parts_state(&self) -> Vec<(u16, usize, usize, usize)> {
        let now = sf_render::buildup::sim_seconds(self.world.tick, 0.0);
        self.live.buildup.states(now)
    }

    /// Frames a fallen building sank before its debris showed (scenario probe).
    pub fn rts_sunk_before_debris(&self) -> u32 {
        self.rts.sunk_before_debris
    }

    /// How many buildings placed in play show their ground decal (render-r64's probe
    /// `rts.decals_shown`; a hidden node's transform has a zero first row).
    pub fn decals_shown(&self) -> usize {
        self.rts
            .construction
            .nodes
            .values()
            .filter(|n| {
                n.decal
                    .and_then(|d| self.live.base_transforms.get(d))
                    .is_some_and(|t| t.0[0][0] != 0.0)
            })
            .count()
    }

    /// How far each building placed in play is drawn risen and whether its scaffold stands
    /// (the scenarios read it): `(index, fraction, scaffold shown)`.
    pub fn construction_state(&self) -> Vec<(u16, f32, bool)> {
        self.rts
            .construction
            .nodes
            .iter()
            .filter_map(|(i, n)| {
                let r = self.world.rts.records.get(i)?;
                let shown = n
                    .frame
                    .and_then(|f| self.live.base_transforms.get(f))
                    .is_some_and(|t| t.0[0][0] != 0.0);
                Some((
                    *i,
                    sf_render::objects::construction_fraction(r.build_up, r.build_max),
                    shown,
                ))
            })
            .collect()
    }

    /// Set a monument's rally point at `cell` (RTS-01-43): the command 0xFD4 when the cell takes
    /// it, else the refusal sound and line. Shared by the rally click (left, after the tool's
    /// button) and the right click on the ground with the monument selected (r60 owner decision:
    /// the original has no rally button, `CUiMouseBehaviourSetRallyPoint` 0x00A39A40).
    pub(super) fn set_rally_point(&mut self, object: u16, cell: Cell) {
        let player = self.player();
        if self.world.rally_allowed(player, object, cell) {
            self.queue(sf_game::Command::SetRallyPoint {
                player,
                monument: object,
                cell,
            });
            // `kUiSoundSetRallyPointSuccess` (`ui_place_flag.wav`), RTS-01-43.
            self.ui_sound(sf_sound::UiCue::SetRallyPointSuccess);
            // After the command the behaviour plays `RallyFade` (2008) once at the clicked cell
            // (0x00A39A40 -> 0x00883C70): a fading flag and the ground wave.
            let tick = self.sim_tick();
            self.rts.rally_fades.retain(|(c, _)| *c != cell);
            self.rts.rally_fades.push((cell, tick));
            self.rts.note = format!("Rally point set at ({}, {})", cell.x, cell.y);
            eprintln!(
                "spellforce: rally point of monument {object} set at ({}, {})",
                cell.x, cell.y
            );
        } else {
            self.ui_sound(sf_sound::UiCue::SetRallyPointFailed);
            self.rts.note = "No rally point there".into();
            self.notice("No rally point there");
        }
    }

    /// A ground move order went to `cell`: play the move tool's `Cursor` dust there
    /// (EFFECT-02-16, 0x00A3F780 -> 0x007A58F0). A second click on the same cell restarts its
    /// puff. Render-side only (the app's own list, played by the effects pass at Lighting
    /// Extreme); the sim is not touched.
    pub(super) fn note_click_dust(&mut self, cell: Cell) {
        let tick = self.sim_tick();
        self.rts.click_dusts.retain(|(c, _)| *c != cell);
        self.rts.click_dusts.push((cell, tick));
    }

    /// A left click in the world: while a plan is chosen it places the building (a shift click
    /// queues the placement); else a click on a monument or a building selects it. `true` when
    /// the click was used.
    pub(super) fn rts_left_click(
        &mut self,
        cell: Option<Cell>,
        picked: Option<u16>,
        shift: bool,
    ) -> bool {
        let Some(cell) = cell else {
            return false;
        };
        // The rally tool owns the left click while it is armed (0x00A36C70): the clicked cell
        // becomes the monument's rally point, or the click is refused, and the tool puts itself
        // away either way.
        if let Some(object) = self.rts.rally {
            if !self.set_rally_follow(object, picked) {
                self.set_rally_point(object, cell);
            }
            self.rts.rally = None;
            self.refresh_rts();
            return true;
        }
        if let Some(kind) = self.rts.placing {
            // The global menu's shift click queues the plan (UI-01-53); the worker's own row has
            // no queue (the engine's build command is the selection's walk, RTS-01-37), so its
            // shift click places at once and keeps the plan chosen.
            let keep_chosen = shift && self.rts.placing_via_worker;
            if shift && !keep_chosen {
                self.queue_build(kind, cell);
                return true;
            }
            match self.place_with_workers(
                kind,
                cell,
                self.placing_angle(),
                true,
                true,
                PlaceWhat::Click { keep_chosen },
            ) {
                // Placed: the answer runs the note, the missing-deposit notice and the menu
                // (`Game::absorb_placed`), on this click in a single game.
                Ok(()) => {}
                Err(why) => {
                    self.ui_sound(sf_sound::UiCue::BuildHouseFailed);
                    eprintln!(
                        "spellforce: {} not placed at ({}, {}): {why}",
                        self.rts.texts.building(kind),
                        cell.x,
                        cell.y
                    );
                    self.rts.note = why.clone();
                    self.notice(&why);
                }
            }
            return true;
        }
        if picked.is_some() {
            self.rts.building = None;
            self.rts.monument = None;
            self.rts.object = None;
            return false;
        }
        // A building drawn under the pointer, or on the clicked cell, is selected before a stone
        // near it: the stone's hit is a radius of ours and a tall building stands over cells around
        // its anchor (INPUT-01-28's rule, the right click; the playtest's left click on a building
        // beside a stone selected the stone, pt-grey4 G4-11). The pick projects with the window's
        // current viewport (the pointer event's), not the placement preview's.
        // The one pick rule decides (`select_pick`): a building only when it is the winner, a
        // chest or another side's figure in front of it takes the click; the cell lookup is the
        // fallback of a click the ray test missed altogether.
        let building = match self
            .cursor
            .and_then(|at| self.select_pick(at, self.viewport))
        {
            Some(super::pickrule::Picked::Building(b)) => Some(b),
            Some(_) => None,
            None => self.building_at(cell),
        };
        if let Some(b) = building {
            let menu_open = self.rts.build_menu_open;
            // The select tool's sound for a building newly picked (0x00A3D1A0, SOUND-01-56).
            if self.rts.building != Some(b) {
                self.ui_sound(sf_sound::UiCue::SelectBuilding);
            }
            self.select_building(Some(b));
            // A click outside the menu that only selects something leaves the menu up (bqueue21).
            self.keep_build_menu_open(menu_open);
            return true;
        }
        if let Some(m) = self.stone_under(cell) {
            let menu_open = self.rts.build_menu_open;
            self.select_monument(Some(m));
            self.keep_build_menu_open(menu_open);
            return true;
        }
        // A resource deposit is **no selectable entity**: its hover ring and cursor are the
        // gathering behaviours' (`0x00A3B3A0`: CutTree, CrushStone and CollectIron accept only
        // their own resource ranges, and only while the selection holds a worker - the cursor
        // that rings it, UI-01-331), and no selection list of the select tool holds a
        // map object. A left click on a tree, a stone or any other deposit reads as the ground
        // under it; the right click keeps harvest and loot as before (INPUT-01-07). Owner
        // 2026-12-06: "Several resources (trees, stones) are still selectable entities (via left
        // click), but shouldn't be." The branch that selected it was M-A L1 (ecadb0ed8), before
        // the object rings were re-read; it is removed here (UI-01-R28-monsel-1).
        // A portal is selected: the portal walk's click and its ring are the original's
        // (0x00887F30 around its select size; CAMPAIGN-01-14).
        let object = self.portal_under(cell).map(SelectedObject::Portal);
        if let Some(object) = object {
            self.rts.building = None;
            self.rts.monument = None;
            self.rts.object = Some(object);
            self.select(None);
            self.rts.note = String::new();
            self.refresh_rts();
            eprintln!("spellforce: selected object at ({}, {})", cell.x, cell.y);
            return true;
        }
        self.rts.building = None;
        self.rts.monument = None;
        self.rts.object = None;
        false
    }

    /// A right click in the world: cancels a placement; the hero claims a monument; workers
    /// gather from an object, build a site or go to work at a building. `true` when used.
    pub(super) fn rts_right_click(&mut self, cell: Cell, picked: Option<u16>) -> bool {
        if self.rts.placing.is_some()
            || !self.rts.build_queue.is_empty()
            || self.rts.build_menu_open
            || self.rts.rally.is_some()
        {
            // A right click puts the rally tool away too (0x00A36C70).
            self.player_right_cancel();
            return true;
        }
        // A right click that lands on one of the player's own figures (the hero standing on or
        // by the monument after a claim walk a cutscene cut short) is no order on that figure:
        // it is the ground or object beneath, so the monument under it can still be claimed.
        // Only another's figure takes the click (attack, talk, loot).
        let own = picked
            .and_then(|p| self.figure(p))
            .is_some_and(|f| f.owner == self.player());
        if picked.is_some() && !own {
            return false;
        }
        let workers = self.selected_workers();
        if !workers.is_empty() {
            // A sapling takes no gather order (0x006F8AFF): the click goes on as on open ground.
            let grown = |id: &u16| {
                let o = self.world.rts.objects.resources.get(id);
                o.is_some_and(sf_game::rts::objects::ResourceObject::takes_gather_order)
            };
            if let Some(object) = self.resource_at(cell).filter(grown) {
                let kind = self
                    .world
                    .rts
                    .objects
                    .resources
                    .get(&object)
                    .and_then(|o| Resource::of_type(o.kind));
                let mut first = true;
                for w in &workers {
                    // The first worker gathers the object itself; the others the kind around the
                    // cell (a command each, applied in this order at the tick's start).
                    if first {
                        self.queue(sf_game::Command::Gather { figure: *w, object });
                        first = false;
                    } else if let Some(k) = kind {
                        self.queue(sf_game::Command::GatherArea {
                            figure: *w,
                            cell,
                            resource: k,
                        });
                    }
                }
                eprintln!(
                    "spellforce: {} worker(s) gather at ({}, {})",
                    workers.len(),
                    cell.x,
                    cell.y
                );
                // The gather tool's accepted order: a worker answers (103, 0x00A39600) and the
                // click itself plays the behaviour's success sample (SOUND-01-41).
                self.voice_work_order(&workers);
                if let Some(kind) = kind {
                    self.ui_sound(gather_click_cue(kind));
                }
                return true;
            }
            if let Some(b) = self
                .building_at(cell)
                .or_else(|| self.building_under_pointer())
            {
                let rec = self.world.rts.records.get(&b).cloned();
                if let Some(r) = rec.filter(|r| r.owner == self.player()) {
                    // A damaged building is repaired before anybody works in it, a full crew
                    // or none (RTS-01-36).
                    if r.is_complete() && !self.world.needs_repair(b) {
                        for w in &workers {
                            self.queue(sf_game::Command::Employ {
                                figure: *w,
                                building: b,
                            });
                        }
                    } else {
                        self.queue(sf_game::Command::Build {
                            workers: workers.clone(),
                            building: b,
                        });
                    }
                    // The behaviour's pair here is the walk's, not the StartWorkAtBuilding one
                    // (0x00A3C350, SOUND-01-55).
                    self.ui_sound(sf_sound::UiCue::GotoSuccess);
                    // Work at a building / help to build (103, 0x00A39E10).
                    self.voice_work_order(&workers);
                    return true;
                }
            }
        }
        if let Some(m) = self.stone_under(cell) {
            let holder = self.world.rts.monuments.get(&m).map(|s| s.owner);
            let mine = holder == Some(self.player());
            // A stone **another player** holds with figures selected: the engine's monument
            // attack (CUiMouseBehaviourObjectAttackMonument, command `0xFB8` -> job 8,
            // RTS-01-48).
            if !mine && holder.is_some_and(|o| o != 0) {
                let fighters: Vec<u16> = self
                    .selection()
                    .iter()
                    .copied()
                    .filter(|s| self.figure(*s).is_some_and(|f| f.owner == self.player()))
                    .collect();
                // With nobody the validator lets through (0x00A393E0: armed, power in the stone, a
                // free slot) the behaviour is not taken and the click is the group's walk.
                let may = fighters
                    .iter()
                    .any(|f| self.world.monument_attack_order_valid(*f, m, false));
                if !fighters.is_empty() && !may {
                    return false;
                }
                if !fighters.is_empty() {
                    for f in fighters {
                        self.queue(sf_game::Command::AttackMonument {
                            figure: f,
                            object: m,
                            all: false,
                        });
                    }
                    self.ui_sound(sf_sound::UiCue::AttackBuildingSuccess);
                    self.rts.note = "Attack the stone".into();
                    return true;
                }
            }
            // Taking a stone is the monument window's own action and the player's click on it:
            // the tutorial teaches "select it and click the rune symbol" (UI-01-55) and RTS-01-15
            // records that the engine claims from the window's button. A right click on a stone in
            // reach keeps the instant try (`0xFC9` has no channel and no pending state,
            // RTS-01-34); a click on one out of reach is an ordinary walk order, so walking past a
            // free stone no longer takes it - before, the right click armed a walk-and-claim and
            // every stone the player walked to was taken without a click (pt-tut2 U2/U2b/U6/U13).
            // A bindstone is bound to instead, whoever holds it (CAMPAIGN-01-13).
            if self.is_bindstone(m) {
                if !mine && self.bindstone_in_reach(m) {
                    self.bind_to(m);
                    return true;
                }
            } else if !mine && self.world.claim_in_range(self.player(), m) {
                self.claim_now(m);
                return true;
            }
        }
        // A right click on the ground with a monument of the player's selected: its rally point
        // (RTS-01-43, the owner's decision: no button; the right click is the behaviour).
        if let Some(object) = self.rts.monument {
            if self.set_rally_follow(object, picked) {
                self.refresh_rts();
                return true;
            }
            if picked.is_none() {
                self.set_rally_point(object, cell);
                self.refresh_rts();
                return true;
            }
        }
        false
    }

    /// RallyFollow (ours, idea from the RallyFollow mod by Somka; always on since 2026-11-25, no
    /// setting): a rally click on one of the player's own figures puts the monument's rally flag
    /// on it (`Command::SetRallyFollow`, RTS-01-45); the units the monument produces then follow
    /// it. `true` when the click was used that way.
    pub(super) fn set_rally_follow(&mut self, object: u16, picked: Option<u16>) -> bool {
        let player = self.player();
        let Some(figure) = picked else {
            return false;
        };
        if !self.figure(figure).is_some_and(|f| f.owner == player) {
            return false;
        }
        self.queue(sf_game::Command::SetRallyFollow {
            player,
            monument: object,
            figure,
        });
        self.ui_sound(sf_sound::UiCue::SetRallyPointSuccess);
        self.rts.note = "Rally flag on the unit: new units follow it".into();
        true
    }

    /// The hero walks to a monument and claims it on arrival (the right click on it).
    pub fn order_claim(&mut self, object: u16) {
        self.rts.pending_claim = Some(object);
        self.rts.claim_spot = None;
        if let Some(spot) = self.world.claim_spot(self.hero, object) {
            self.queue(sf_game::Command::Walk {
                figure: self.hero,
                to: spot,
                run: true,
            });
            self.rts.claim_spot = Some(spot);
        } else {
            // No standing place to walk to: the command is one instant try (0xFC9 has no
            // channel and no pending state, RTS-01-34), never an armed claim that fires
            // whenever the hero happens by.
            if !self.is_bindstone(object) {
                self.claim_now(object);
            } else if self.bindstone_in_reach(object) {
                self.bind_to(object);
            } else {
                self.rts.pending_claim = None;
            }
        }
    }

    /// Whether the Bind button of `object` is open to the player ([`Game::bind_possible`]).
    fn bindstone_in_reach(&self, object: u16) -> bool {
        let (w, player) = (&self.world, self.player());
        w.rts
            .monuments
            .get(&object)
            .is_some_and(|m| self.bind_possible(w, player, m))
    }

    /// The Bind button's test (0x00A4FBB0): the player's living avatar stands within 10 cells of
    /// the stone.
    fn bind_possible(&self, w: &World, player: u16, m: &sf_game::rts::Monument) -> bool {
        use sf_game::figure::figure_flags::{DEAD, RESERVED_ONLY};
        w.avatar_of(player)
            .and_then(|a| w.figure(a))
            .is_some_and(|f| {
                !f.has_flag(DEAD | RESERVED_ONLY)
                    && sf_game::buildings::engine_distance(f.cell, m.cell)
                        <= sf_game::rts::monument::CLAIM_RANGE
            })
    }

    fn is_bindstone(&self, object: u16) -> bool {
        self.world
            .rts
            .monuments
            .get(&object)
            .is_some_and(|m| m.is_bindstone())
    }

    /// The Bind button of a bindstone (0x00A4E9D0 -> 0x006A0940, command `0x1F95` with the stone's
    /// cell, cue `kUiSoundPlayerBind`; CAMPAIGN-01-13). The claim `0xFC9` is no part of it: the
    /// original's window sends that for the monument types 0 to 6 only (0x00A4EDD0).
    fn bind_to(&mut self, object: u16) {
        self.rts.pending_claim = None;
        self.rts.claim_spot = None;
        let Some(cell) = self.world.rts.monuments.get(&object).map(|m| m.cell) else {
            return;
        };
        let player = self.player();
        self.ui_sound(sf_sound::UiCue::PlayerBind);
        self.queue(sf_game::Command::BindStone { player, cell });
    }

    /// The claim command at once (RTS-01-34): the validator answers on the spot, a refusal is
    /// shown and nothing stays armed.
    fn claim_now(&mut self, object: u16) {
        self.rts.pending_claim = None;
        self.rts.claim_spot = None;
        // The instant try is a command too; its answer sets the note.
        let player = self.player();
        self.queue(sf_game::Command::ClaimMonument { player, object });
    }

    /// Whether the hero's current (or next) order is still the walk to `spot`.
    pub(super) fn hero_walks_to(&self, spot: Option<Cell>) -> bool {
        let Some(spot) = spot else {
            // A claim from the panel button: no walk of its own.
            return true;
        };
        self.figure(self.hero).is_some_and(|f| {
            let to = (spot.x, spot.y);
            (f.job.id == sf_game::JobId::GOTO && f.job.walk_to == to)
                || (f.next_job.id == sf_game::JobId::GOTO && f.next_job.walk_to == to)
        })
    }

    /// Place the chosen plan at `cell` with the selected workers (the left click while placing).
    pub fn place_chosen(&mut self, cell: Cell) -> bool {
        self.rts.placing.is_some() && self.rts_left_click(Some(cell), None, false)
    }

    /// The queued placements (the plan and its cell), of which the front starts next.
    pub fn build_queue(&self) -> Vec<QueuedBuild> {
        self.rts.build_queue.iter().copied().collect()
    }

    /// Do what a panel button asks.
    pub fn rts_action(&mut self, action: RtsAction) {
        let player = self.player();
        match action {
            RtsAction::Claim => {
                if let Some(m) = self.rts.monument {
                    // The panel button is the engine's own claim command: answered at once.
                    self.claim_now(m);
                }
            }
            RtsAction::QueueWorker | RtsAction::QueueUnit(_) => {
                let Some(m) = self.rts.monument else { return };
                let item = match action {
                    RtsAction::QueueUnit(u) => ProductionItem::Unit(u),
                    _ => ProductionItem::Worker,
                };
                // The queue entry is a command; a refusal comes back with the answers.
                self.ui_sound(sf_sound::UiCue::RecruitUnit);
                self.queue(sf_game::Command::QueueProduction {
                    player,
                    monument: m,
                    item,
                });
            }
            RtsAction::SummonHero(slot) => {
                let Some(m) = self.rts.monument else { return };
                self.ui_sound(sf_sound::UiCue::RecruitUnit);
                self.queue(sf_game::Command::SummonHero {
                    player,
                    monument: m,
                    slot,
                });
            }
            RtsAction::ArmyLevel { side, level } => {
                self.ui_sound(sf_sound::UiCue::Click);
                self.queue(sf_game::Command::ArmyLevel {
                    player,
                    side: usize::from(side),
                    level,
                });
            }
            RtsAction::Upgrade { building, upgrade } => self.buy_upgrade(building, upgrade),
            RtsAction::CancelLast => {
                if let Some(m) = self.rts.monument {
                    self.queue(sf_game::Command::CancelProduction {
                        player,
                        monument: m,
                    });
                }
            }
            RtsAction::Place(kind) => {
                // The worker's own row: the choice is the row's, so the global menu goes (the
                // two surfaces never share a chosen plan, RTS-01-103). Only the selection
                // builds and the global queue is not used.
                self.close_build_menu();
                self.choose_build(kind);
                self.rts.placing_via_worker = self.rts.placing == Some(kind);
            }
            RtsAction::BindStone => {
                if let Some(object) = self.rts.monument {
                    self.bind_to(object);
                }
            }
            RtsAction::BindPoints => {
                // `<Ctrl>btnTravel` (0x00A4F1E0) opens the travel window; the Bind command is the
                // Bind button's own (CAMPAIGN-01-14/15).
                self.open_bind_travel();
            }
            RtsAction::OpenRuneboard => {
                if let Some(ui) = self.ui.as_mut() {
                    ui.open_runeboard();
                }
            }
            RtsAction::SetRallyPoint => {
                if let Some(m) = self.rts.monument {
                    self.arm_rally(m);
                }
            }
            RtsAction::WorkerSlot { filled } => self.worker_slot_click(filled),
            RtsAction::ReleaseMonument => {
                // The Abandon button's click (CUiMonument 0x00A4EA60, UI-01-118) asks the
                // confirm (0x009EC9B0 -> 0x009DE450); nothing is sent yet.
                let question = self.rts.monument.and_then(|object| {
                    let w = &self.world;
                    let m = w.rts.monuments.get(&object)?;
                    // 0x00A4EA60's request kind: 2 the hero monument, 0 a race monument.
                    let hero = w.monument_slot_race(m).is_none() && !m.is_bindstone();
                    Some(Asked::Release { object, hero })
                });
                if let Some(question) = question {
                    self.ask(question);
                }
            }
            RtsAction::DestroyBuilding => {
                // The button's click asks the confirm (text 8218); nothing is sent yet.
                if let Some(building) = self.rts.building {
                    self.ask(Asked::Destroy(building));
                }
            }
            RtsAction::Confirm(ok) => self.answer_confirm(ok),
            RtsAction::Gap => {}
        }
    }

    /// Arm the rally tool for `object` (the monument window's rally button, INPUT-01-25): the
    /// next left click chooses the cell its produced figures walk to (command `0xFD4`). Arming it
    /// puts the cast tool and a placement away, as the engine's one armed tool does.
    pub fn arm_rally(&mut self, object: u16) {
        self.armed = None;
        self.rts.placing = None;
        self.close_build_menu();
        self.rts.rally = Some(object);
        self.rts.note = "Left click the rally point; right click puts the tool away".into();
    }

    /// The monument a rally point is being set for, if the rally tool is armed (the scenario
    /// probe).
    pub fn rts_rally_armed(&self) -> Option<u16> {
        self.rts.rally
    }

    /// How many buildings fly a flag, and how many the occupied pennant (RENDER-01-37, the
    /// scenario probe).
    pub fn building_flag_counts(&self) -> (usize, usize) {
        self.live.building_flags.counts()
    }

    /// The cells the rally flags stand at (RTS-01-43, the scenario probe).
    pub fn rts_rally_flags(&self) -> Vec<[u16; 2]> {
        self.live.rally.cells().iter().map(|c| [c.x, c.y]).collect()
    }

    /// The cells the ground click's `Cursor` dust still plays at (EFFECT-02-16, the probe).
    pub fn rts_click_dusts(&self) -> Vec<[u16; 2]> {
        self.rts
            .click_dusts
            .iter()
            .map(|(c, _)| [c.x, c.y])
            .collect()
    }

    /// The cells the rally click's `RallyFade` flags still fade at (RTS-01-43, the probe).
    pub fn rts_rally_fades(&self) -> Vec<[u16; 2]> {
        self.live
            .rally
            .fading_cells()
            .iter()
            .map(|c| [c.x, c.y])
            .collect()
    }

    /// The building types the player's plan board holds for `race` (RTS-01-17), in board order.
    fn building_plans(&self, race: u8) -> Vec<u8> {
        self.world.building_plans(self.player(), race)
    }

    /// The board item of a building (its picture, RTS-01-17).
    /// The tag of the portrait job on the building worker.
    const TAG_BUILDING: u64 = 9_001;
    /// The tag of the portrait job on the portrait worker for a monument's or bindstone's own
    /// model (UI-01-R28-monsel-1). A distinct range: a building kind is 0..=255, an object kind
    /// up to 0x10FF, so the two ranges never meet.
    const TAG_MONUMENT: u64 = 10_000;

    /// Lay the selected building's rendered portrait into the panel's view (r48, ours): the
    /// picture is made for the window's square on the portrait worker, once per kind. The kinds
    /// the player owns are asked for ahead (one at a time), so selecting a building finds its
    /// picture ready on the first frame (item 49b). A selected monument or bindstone carries its
    /// engine object kind (0x301, 0x303..=0x309) here and takes its own model's picture
    /// (UI-01-R28-monsel-1).
    fn with_building_portrait(
        &mut self,
        mut view: sf_ui::rtspanel::RtsView,
    ) -> sf_ui::rtspanel::RtsView {
        self.poll_building_portrait();
        let selected = view.building_kind;
        if let Some(kind) = selected {
            if kind >= MONUMENT_KIND_MIN {
                if let Some(pic) = self.monument_portraits.get(&kind) {
                    // A handle, not a copy of the surface: this runs every tick.
                    view.building = Some(std::sync::Arc::clone(pic));
                    view.building_rev = self.building_portrait_rev;
                } else {
                    self.ask_monument_portrait(kind);
                }
            } else if let Some(pic) = self
                .building_portraits
                .get(&u8::try_from(kind).unwrap_or(0))
            {
                // A handle, not a copy of the surface: this runs every tick.
                view.building = Some(std::sync::Arc::clone(pic));
                view.building_rev = self.building_portrait_rev;
            } else {
                self.ask_building_portrait(u8::try_from(kind).unwrap_or(0));
            }
        }
        self.prefetch_building_portraits();
        view
    }

    /// Ask for the portrait of one own building kind not yet asked for, while no other ask is
    /// still on the worker (the bust is built on this thread, ~20 ms a kind).
    fn prefetch_building_portraits(&mut self) {
        let pending = self
            .building_portrait_asked
            .keys()
            .any(|k| !self.building_portraits.contains_key(k));
        if pending {
            return;
        }
        let player = self.player();
        let next = self
            .world
            .rts
            .records
            .values()
            .filter(|r| r.owner == player)
            .map(|r| r.kind)
            .find(|k| !self.building_portrait_asked.contains_key(k));
        if let Some(kind) = next {
            self.ask_building_portrait(kind);
        }
    }

    /// Ask for the portraits of every own building kind at once, behind the loading screen
    /// (hitch-final): the prefetch above asks one kind a tick, and each ask builds its bust on
    /// the window thread (47-82 ms in the release game on the Eloni save), a slow frame per kind.
    pub(super) fn warm_building_portraits(&mut self) {
        let player = self.player();
        let kinds: std::collections::BTreeSet<u8> = self
            .world
            .rts
            .records
            .values()
            .filter(|r| r.owner == player)
            .map(|r| r.kind)
            .collect();
        for kind in kinds {
            self.ask_building_portrait(kind);
        }
    }

    /// Hand the portrait of `kind` to the worker (once per kind).
    ///
    /// The picture's geometry and textures are made **on the portrait thread** (placestutter20):
    /// reading the building's meshes and decoding its textures on this thread cost 0.8-83 ms of
    /// a placement's frame (the bust of the dark-elf breeder, 83 ms). The painting was already
    /// off the frame; the bust now follows it there.
    pub(super) fn ask_building_portrait(&mut self, kind: u8) {
        if self.building_portrait_asked.contains_key(&kind) {
            return;
        }
        const BUILDING_YAW: f32 = std::f32::consts::FRAC_PI_2 + std::f32::consts::FRAC_PI_4;
        let Some((art, _)) = self.figure_art.as_ref() else {
            return;
        };
        let began = std::time::Instant::now();
        let library = self
            .rts
            .construction
            .library
            .get_or_insert_with(|| sf_render::objects::ObjectLibrary::load(art));
        let stems = library.building_portrait_stems(kind);
        // A kind none of whose meshes the install ships has no portrait: it is not marked as
        // asked, or the pictures would be waited for forever.
        if !stems.iter().any(|s| art.exists(&format!("mesh/{s}.msb"))) {
            return;
        }
        // A copy for the portrait thread.
        let art = art.detached();
        if crate::perf_probe::profiling() {
            eprintln!(
                "profile: building portrait kind {kind}: handed to the portrait thread in {:.1} ms",
                began.elapsed().as_secs_f64() * 1000.0
            );
        }
        self.building_portrait_asked
            .insert(kind, std::time::Instant::now());
        // The detail window is a 166-px square on the canvas; rendered at twice that, the
        // HUD's own scaling lays it in. One tag a kind: the worker keeps the latest job of a tag.
        self.building_portrait_worker.submit_built(
            Self::TAG_BUILDING + u64::from(kind),
            (u32::from(kind), 0, 0),
            Box::new(move || sf_ui::Bust::from_object_parts(&art, &stems, BUILDING_YAW)),
            (332, 332),
            1.0,
        );
    }

    /// Whether the selected building's rendered portrait is in (the scenario probe, r48).
    pub fn building_portrait_probe(&self) -> bool {
        self.rts_view().building_kind.is_some_and(|kind| {
            kind < MONUMENT_KIND_MIN
                && self
                    .building_portraits
                    .contains_key(&u8::try_from(kind).unwrap_or(0))
        })
    }

    /// Whether the selected monument's or bindstone's rendered picture is in (the scenario
    /// probe, UI-01-R28-monsel-1).
    pub fn monument_portrait_probe(&self) -> bool {
        self.rts_view().building_kind.is_some_and(|kind| {
            kind >= MONUMENT_KIND_MIN
                && self
                    .monument_portraits
                    .contains_key(&self.world.engine_monument(kind))
        })
    }

    /// Hand the picture of a selected monument or bindstone to the portrait worker (the same
    /// square and worker as a building's, UI-01-R28-monsel-1). The picture is the stone's own
    /// model as the object library registers it (`sql_object.lua`: 0x301
    /// `worlditem_player_monument_main`, 0x303.. `building_<race>_monument_main`; the row's
    /// `_decal` is its ground plate and stays out). Its turning is ours, like the building
    /// portrait's.
    pub(super) fn ask_monument_portrait(&mut self, kind: u16) {
        let kind = self.world.engine_monument(kind);
        if self.monument_portrait_asked.contains_key(&kind) {
            return;
        }
        const MONUMENT_YAW: f32 = std::f32::consts::FRAC_PI_2 + std::f32::consts::FRAC_PI_4;
        let Some((art, _)) = self.figure_art.as_ref() else {
            return;
        };
        let library = self
            .rts
            .construction
            .library
            .get_or_insert_with(|| sf_render::objects::ObjectLibrary::load(art));
        let stems = library.monument_portrait_stems(kind);
        // A kind none of whose meshes the install ships has no picture: it is not marked as
        // asked, or the picture would be waited for forever.
        if !stems.iter().any(|s| art.exists(&format!("mesh/{s}.msb"))) {
            return;
        }
        // A copy for the portrait thread.
        let art = art.detached();
        self.monument_portrait_asked
            .insert(kind, std::time::Instant::now());
        self.building_portrait_worker.submit_built(
            Self::TAG_MONUMENT + u64::from(kind),
            (u32::from(kind), 0, 0),
            Box::new(move || sf_ui::Bust::from_object_parts(&art, &stems, MONUMENT_YAW)),
            (332, 332),
            1.0,
        );
    }

    /// Take the building and monument portraits that finished on the portrait thread
    /// (PERF-01-R27-perf240-1: the load may take them before its first frame).
    pub fn poll_portraits(&mut self) {
        self.poll_building_portrait();
    }

    /// Take the finished pictures of the portrait worker; true when a picture arrived.
    fn poll_building_portrait(&mut self) -> bool {
        let mut got = false;
        for done in self.building_portrait_worker.poll() {
            if (Self::TAG_BUILDING..Self::TAG_BUILDING + 256).contains(&done.tag) {
                let kind = u8::try_from(done.meta.0).unwrap_or(0);
                self.building_portraits
                    .insert(kind, std::sync::Arc::new(done.pic));
                self.building_portrait_rev += 1;
                got = true;
            } else if done.tag >= Self::TAG_MONUMENT {
                let kind = u16::try_from(done.meta.0).unwrap_or(0);
                self.monument_portraits
                    .insert(kind, std::sync::Arc::new(done.pic));
                self.building_portrait_rev += 1;
                got = true;
            }
        }
        got
    }

    /// Wait (up to 2 s) for the asked pictures: a capture shows the portrait, so a scenario's
    /// captures repeat. The frame loop never calls this. Nothing asked means nothing to wait
    /// for: the common case (no building selected) must not burn the whole 2 s budget on every
    /// capture (perf-r50 item 3).
    pub(crate) fn settle_building_portrait(&mut self) {
        let outstanding = |s: &Self| {
            s.building_portrait_asked
                .keys()
                .any(|k| !s.building_portraits.contains_key(k))
                || s.monument_portrait_asked
                    .keys()
                    .any(|k| !s.monument_portraits.contains_key(k))
        };
        if !outstanding(self) {
            return;
        }
        let started = std::time::Instant::now();
        while started.elapsed().as_secs_f32() < 2.0 {
            self.poll_building_portrait();
            if !outstanding(self) {
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(4));
        }
    }

    /// The plan item whose picture a building kind shows: its own board item, else the shipped
    /// building's it plays (FACTION-01: the 2012 picture rows are the engine's), else the plan
    /// item the item table gives the kind.
    pub(super) fn building_icon(&self, kind: u8) -> Option<u16> {
        let catalog = self.world.rts.catalog.as_ref();
        catalog
            .and_then(|c| c.plans.building_board(kind))
            .or_else(|| catalog.and_then(|c| c.plans.building_board(c.engine_building(kind))))
            .or_else(|| self.rts.texts.building_plan.get(&kind).copied())
            .or_else(|| {
                let engine = self.world.engine_building(kind);
                self.rts.texts.building_plan.get(&engine).copied()
            })
    }

    /// The plan item whose picture a unit shows: its own board item, else the shipped unit's it
    /// plays (FACTION-01), else the plan item the item table gives the unit.
    fn unit_icon(&self, unit: u16) -> Option<u16> {
        let catalog = self.world.rts.catalog.as_ref();
        catalog
            .and_then(|c| c.plans.unit_board(unit))
            .or_else(|| catalog.and_then(|c| c.plans.unit_board(c.engine_unit(unit))))
            .or_else(|| self.rts.texts.unit_plan.get(&unit).copied())
            .or_else(|| {
                let engine = self.world.engine_unit(unit);
                self.rts.texts.unit_plan.get(&engine).copied()
            })
    }

    /// The tooltip of the figure, building or monument the 3D view has under the pointer
    /// (UI-01-44): the figure's name, level and numbers; a building's name with the description
    /// of its type and its state; a monument's name.
    ///
    /// The owner's choice (12-23, UI-01-343): while the name stands over the same thing
    /// (UI-01-339) the box leaves its title out, a figure's level stays as a line, and a box
    /// left without a line is not shown. The box keeps off the name.
    pub fn world_tip(&mut self, viewport: (u32, u32)) -> Option<sf_ui::Tip> {
        // A pinned view draws no name (`marks_overlay`).
        let label = self
            .hover_label(viewport)
            .filter(|_| crate::scenario::view().is_none());
        let (entity, mut tip) = self.world_box(viewport, label.as_ref().map(|l| l.entity))?;
        let Some(label) = label else {
            return Some(tip);
        };
        if label.entity == entity {
            tip.title.clear();
            if let Some(f) = self.hover.and_then(|slot| self.world.figure(slot)) {
                tip.body = format!("{} {}\n{}", self.rts.texts.level_word, f.level, tip.body);
            }
            if tip.is_empty() {
                return None;
            }
        }
        tip.keep_clear = self.label_box(&label, viewport);
        Some(tip)
    }

    /// Whether the extra hints are on (ours, HINTS-01; `Game.ExtraHints`, default on).
    pub(crate) fn extra_hints(&self) -> bool {
        self.settings.int("Game", "ExtraHints", 1) != 0
    }

    /// An own gatherer's delivery place and how far it is (ours, HINTS-01).
    fn delivery_line(&self, slot: u16) -> Option<String> {
        use sf_game::rts::hints::DeliveryPlace;
        if !self.extra_hints() {
            return None;
        }
        let (place, cells) = self.world.delivery_of(self.player(), slot)?;
        let name = match place {
            DeliveryPlace::Building(kind) => self.rts.texts.building(kind),
            DeliveryPlace::Monument(kind) => self.rts.texts.objects.get(&kind)?.clone(),
        };
        Some(
            sf_ui::own_text::tr(sf_ui::extra_hints::CARRIES)
                .replacen("{}", &name, 1)
                .replacen("{}", &cells.to_string(), 1),
        )
    }

    /// The wait the worker command's tooltip tells (ours, HINTS-01).
    pub(crate) fn worker_wait_hint(&self) -> Option<sf_game::rts::hints::WorkerWait> {
        let object = self.rts.monument.filter(|_| self.extra_hints())?;
        self.world.worker_wait(self.player(), object)
    }

    /// The box beside the pointer with its title, and what it is about. `named`: what has its
    /// name drawn over it; a building's description then comes without its own heading.
    fn world_box(
        &self,
        viewport: (u32, u32),
        named: Option<(u8, u32)>,
    ) -> Option<((u8, u32), sf_ui::Tip)> {
        use super::marks::{NAME_BUILDING, NAME_DEPOSIT, NAME_FIGURE, NAME_MONUMENT};
        let ui = self.ui.as_ref()?;
        if ui.pointer_over_ui() || self.right.is_some() || self.middle_down || self.in_cutscene() {
            return None;
        }
        if let Some(slot) = self.hover {
            let mut tip = ui.figure_tip(&self.world, slot, self.hero)?;
            if let Some(line) = self.delivery_line(slot) {
                tip.body.push('\n');
                tip.body.push_str(&line);
            }
            return Some(((NAME_FIGURE, slot.into()), tip));
        }
        let cell = self.cell_under(self.cursor?, viewport)?;
        // Buildings, monuments and deposits are named only where the fog lets the player see
        // them (FOG-01, the same rule the drawing and the picks use).
        if let Some((b, r)) = self
            .building_at(cell)
            .and_then(|b| self.world.rts.records.get(&b).map(|r| (b, r)))
            .filter(|(_, r)| self.cloak_shows_building(r.cell))
        {
            let words = &self.rts.texts.state;
            let mut lines = Vec::new();
            if let Some((head, text)) =
                sf_ui::tipdata::building_ext(u16::from(r.kind)).and_then(|id| ui.ext_text(id))
            {
                if !head.is_empty() && named != Some((NAME_BUILDING, b.into())) {
                    lines.push(head);
                }
                lines.push(text);
            }
            if r.is_complete() {
                lines.push(words.life_line(r.health.saturating_sub(1).into(), r.life_max.into()));
            } else {
                lines.push(words.building_line(r.progress().into()));
            }
            if r.max_workers > 0 {
                lines.push(words.workers_line(r.workers.into(), r.max_workers.into()));
            }
            let tip = sf_ui::Tip::new(self.rts.texts.building(r.kind), lines.join("\n"));
            return Some(((NAME_BUILDING, b.into()), tip));
        }
        if let Some((m, monument)) = self
            .world
            .rts
            .monuments
            .iter()
            .find(|(_, m)| sf_game::path::heuristic(m.cell, cell) <= 2)
            .filter(|(_, m)| self.cloak_shows_object(m.cell))
        {
            let name = self.rts.texts.objects.get(&monument.kind)?.clone();
            return Some(((NAME_MONUMENT, (*m).into()), sf_ui::Tip::new(name, "")));
        }
        // A deposit (tree, stone): its object's name (draft: the original's tip is not read).
        if !self.cloak_shows_object(cell) {
            return None;
        }
        let deposit = self.resource_at(cell)?;
        let object = self.world.rts.objects.resources.get(&deposit)?;
        let name = self.rts.texts.objects.get(&object.kind)?.clone();
        // The amount left in this one: the owner's request, ours. The original's name over the
        // deposit carries what its whole cluster holds (`Game::hover_label`, UI-01-339).
        let amount = self.rts.texts.state.amount_line(object.amount.into());
        let tip = sf_ui::Tip::new(name, amount);
        Some(((NAME_DEPOSIT, deposit.into()), tip))
    }

    /// What the panel shows now.
    pub fn rts_view(&self) -> RtsView {
        let mut view = self.rts_view_bare();
        // The install's "Level" word for the production line (UIG-13): set here so every view
        // of this call carries it.
        view.level_word = self.rts.texts.level_word.clone();
        view
    }

    fn rts_view_bare(&self) -> RtsView {
        let player = self.player();
        let w = &self.world;
        if self.rts.placing.is_some() {
            // The hint goes on the state row; the panel keeps the plan's name out.
            return RtsView {
                building: None,
                building_kind: None,
                lines: vec![self.rts.note.clone()],
                ..RtsView::default()
            };
        }
        if let Some(m) = self.rts.monument.and_then(|m| w.rts.monuments.get(&m)) {
            return self.monument_view(w, player, m);
        }
        if let Some((index, r)) = self
            .rts
            .building
            .and_then(|b| w.rts.records.get(&b).map(|r| (b, r)))
        {
            let words = &self.rts.texts.state;
            let mut lines = Vec::new();
            if r.is_complete() {
                lines.push(words.life_line(r.health.saturating_sub(1).into(), r.life_max.into()));
            } else {
                lines.push(words.building_line(r.progress().into()));
            }
            // (The workers are the slot row's pictures, not a line.)
            // An own finished building offers its upgrades (0x00A46330) and shows the running
            // one's progress. A ruin in its sink window keeps the owner but takes no upgrade.
            let own = r.owner == player && r.is_complete() && r.health > 0;
            let running = own.then(|| self.upgrade_progress(index)).flatten();
            if let Some((upgrade, _)) = running {
                lines.push(
                    words.upgrading_line(
                        self.rts
                            .texts
                            .upgrade_name
                            .get(&upgrade)
                            .map_or("", String::as_str),
                    ),
                );
            }
            // The destroy button (0x00A49760: the row's place 9, `ui_btn_bottom_delete_building`,
            // hint 4553) is the player's own building's; its click asks the confirm (RTS-01-98).
            let mut buttons = if own {
                self.upgrade_buttons(index, r)
            } else {
                Vec::new()
            };
            let owned_standing = r.owner == player && r.health > 0;
            if owned_standing {
                sf_ui::rtspanel::place_release(&mut buttons, destroy_button(&self.rts.texts));
            }
            return RtsView {
                title: self.rts.texts.building(r.kind),
                lines,
                picture: self.building_icon(r.kind),
                building_kind: Some(u16::from(r.kind)),
                progress: running
                    .map(|(_, pct)| pct)
                    .or_else(|| (!r.is_complete()).then(|| r.progress())),
                buttons,
                // The worker slots over a finished building's picture: the record's maximum
                // (`+0x32`) many, the assigned count (`+0x31`) of them filled (0x00A49760).
                // Only the player's own building shows them (0x00A49760 tests the owner).
                worker_row: own.then_some(sf_ui::rtspanel::WorkerRow {
                    race: self.world.engine_race(r.race),
                    max: r.max_workers,
                    assigned: r.workers,
                }),
                ..RtsView::default()
            };
        }
        let Some(race) = self.plan_row_race() else {
            return RtsView::default();
        };
        let catalog = w.rts.catalog.clone();
        // The owner's seventh playtest: the hammer is gone (all figures that can build have no
        // other abilities), so the row starts with the plan buttons themselves.
        let mut buttons = Vec::new();
        buttons.extend(self.building_plans(race).into_iter().map(|kind| {
            let def = catalog
                .as_ref()
                .and_then(|c| c.buildings.get(&kind).cloned())
                .unwrap_or_default();
            // A plan's button is usable when its requirement (RTS-01-10) and cost are met; the
            // tooltip marks the missing building or resource red (UI-01-06, the owner's rule).
            let mut alerts = Vec::new();
            if !w.building_requirement_met(player, kind) && def.requires != 0 {
                if let Ok(building) = u8::try_from(def.requires) {
                    alerts.push(format!("Needs {}", self.rts.texts.building(building)));
                }
            }
            let side = sf_game::rts::goods::side_of_race(def.race);
            let stock = w.rts.stocks.get(player);
            for (good, need) in &def.cost {
                let have = stock.amount(side, *good);
                if have < u32::from(*need) {
                    alerts.push(format!("{}: {have}/{}", self.rts.texts.good(*good), need));
                }
            }
            RtsButton {
                portrait: None,
                icon: self.building_icon(kind),
                action_icon: None,
                caption: self.rts.texts.building(kind).chars().take(4).collect(),
                tip: format!(
                    "{} ({})",
                    self.rts.texts.building(kind),
                    self.rts.texts.cost_text(&def.cost)
                ),
                enabled: alerts.is_empty(),
                alerts,
                ext: sf_ui::tipdata::building_ext(u16::from(kind)),
                count: None,
                action: RtsAction::Place(kind),
            }
        }));
        // The selected workers' portraits fill the detail view; a note of the last order goes
        // on the state row.
        RtsView {
            building: None,
            building_kind: None,
            lines: if self.rts.note.is_empty() {
                Vec::new()
            } else {
                vec![self.rts.note.clone()]
            },
            buttons,
            ..RtsView::default()
        }
    }

    /// The claim test's answer for the window's buttons (0x006B8D60, which 0x00A4FBB0 runs whole
    /// on every update and keeps as the window's state byte), in the validator's order: the reach
    /// first, then the enemies by the stone (UI-01-113).
    fn claim_test(&self, w: &World, player: u16, m: &sf_game::rts::Monument) -> ClaimTest {
        let avatar = w.avatar_of(player).and_then(|a| w.figure(a)).filter(|f| {
            sf_game::buildings::engine_distance(f.cell, m.cell)
                <= sf_game::rts::monument::CLAIM_RANGE
        });
        match avatar {
            None => ClaimTest::TooFar,
            Some(f) if w.monument_guard(f, m.object).is_some() => ClaimTest::EnemiesNear,
            Some(_) => ClaimTest::Passed,
        }
    }

    /// Why a free monument is not claimed, for the window's own line (ours): the enemies by the
    /// stone while they block the claim, or the last command's answer that nobody can claim it.
    /// Any other note is one from before the stone was freed.
    fn claim_refusal(&self, test: ClaimTest) -> Option<String> {
        use sf_game::rts::ClaimError;
        let nobody = self.rts.texts.claim_text(ClaimError::NoAvatar);
        if test == ClaimTest::EnemiesNear {
            Some(self.rts.texts.claim_text(ClaimError::EnemiesNear))
        } else {
            (self.rts.note == nobody).then_some(nobody)
        }
    }

    /// The hint of an unclaimed monument's rune place (0x00A4FBB0): an empty place opens the rune
    /// board in every state, a filled one claims, and names the enemies while they block it.
    fn rune_place_tip(&self, rune: bool, test: ClaimTest) -> String {
        let t = &self.rts.texts;
        match (rune, test) {
            (false, _) => t.runeboard_tip.clone(),
            (true, ClaimTest::EnemiesNear) => t.enemies_tip.clone(),
            (true, _) => t.claim_tip.clone(),
        }
    }

    /// The monument window's claim button (0x00A4FBB0's place button, its click 0x00A4EDD0 sends
    /// the claim `0xFC9` through 0x0069F7B0): the race's rune place while the board holds a rune
    /// of the race, else the bottom bar's monument art. A rune place's test is the claim's own
    /// (0x006B8D60), so it dims exactly when the command would refuse. A bindstone has no claim
    /// button ([`Game::bindstone_view`]).
    /// - The board holds a rune of the race: `ui_btn_rune_slot_<race>_default`, hint 0x11CE
    ///   "Claim Monument"; the click claims (code nibble 2, 0x00A4EDD0) while the claim test
    ///   (0x006B8D60) passes, else the place is refused (alpha 0.7, no code), with hint 0x1BAD
    ///   "Enemies are somewhere close." when they are the reason.
    /// - No rune of the race: `ui_btn_rune_slot_<race>_empty`, hint 0x11DA "Open Runeboard" and
    ///   the click opens the rune board (code nibble 1), in a passed state (alpha 1.0) and a
    ///   refused one (alpha 0.7) alike (0x00A4FBB0 states 1, 2 and 5).
    fn claim_button(
        &self,
        w: &World,
        player: u16,
        m: &sf_game::rts::Monument,
        test: ClaimTest,
    ) -> RtsButton {
        let possible = test == ClaimTest::Passed;
        let race = (!m.is_bindstone())
            .then(|| w.monument_slot_race(m))
            .flatten();
        let held = race.is_some_and(|race| w.worker_item(player, race).is_some());
        let rune_icon = race.map(|race| ActionIcon::ClaimRune {
            // The art is the engine race's (a faction wears its source's, FACTION-01).
            race: w.engine_race(race),
            rune: held,
            possible,
        });
        if let Some(icon) = rune_icon {
            return RtsButton {
                portrait: None,
                icon: None,
                action_icon: Some(icon),
                caption: "Claim".into(),
                tip: self.rune_place_tip(held, test),
                enabled: !held || possible,
                alerts: Vec::new(),
                ext: Some(sf_ui::tipdata::rts::CLAIM),
                count: None,
                action: if held {
                    RtsAction::Claim
                } else {
                    RtsAction::OpenRuneboard
                },
            };
        }
        RtsButton {
            portrait: None,
            icon: None,
            // A monument without a race falls back to the bottom bar's monument art.
            action_icon: Some(ActionIcon::ClaimMonument),
            caption: "Claim".into(),
            tip: "Claim the monument".into(),
            enabled: test != ClaimTest::TooFar,
            alerts: if test == ClaimTest::EnemiesNear {
                vec![self
                    .rts
                    .texts
                    .claim_text(sf_game::rts::ClaimError::EnemiesNear)]
            } else {
                Vec::new()
            },
            ext: Some(sf_ui::tipdata::rts::CLAIM),
            count: None,
            action: RtsAction::Claim,
        }
    }

    fn monument_view(&self, w: &World, player: u16, m: &sf_game::rts::Monument) -> RtsView {
        let title = self
            .rts
            .texts
            .objects
            .get(&m.kind)
            .cloned()
            .unwrap_or_else(|| "Monument".into());
        // A bindstone has the same two buttons whoever holds it (0x00A4FBB0, window type 7).
        if m.is_bindstone() {
            return self.bindstone_view(w, player, title, m);
        }
        if m.owner == 0 {
            let test = self.claim_test(w, player, m);
            let possible = test == ClaimTest::Passed;
            // The hint is ours (the engine's view only names the object), so it is kept in
            // lines the 166-wide detail window holds.
            let lines = if self.rts.pending_claim == Some(m.object) {
                vec!["The hero walks".into(), "to the monument".into()]
            } else if let Some(why) = self.claim_refusal(test) {
                let mut lines = vec!["Not claimed:".to_string()];
                lines.extend(sf_ui::freegame::wrap(&why, REFUSAL_CHARS));
                lines
            } else {
                vec!["Not claimed:".into(), "right click with the hero".into()]
            };
            // The hero monument (type 6) shows one button per hero place of the rune board
            // (0x00A4FBB0): the place's rune art, alpha by the claim test; a place holding a
            // rune is enabled while the test passes and its click claims (0x00A4EDD0, the
            // click's high nibble 2 sends the claim), an empty place opens the rune board
            // (code nibble 1, hint 0x11DA).
            if m.kind == HERO_MONUMENT {
                let board = w.heroes.board(player);
                let buttons = (0..sf_game::heroes::HERO_SLOTS)
                    .map(|place| {
                        let rune = board.heroes.get(place).is_some_and(|i| *i != 0);
                        RtsButton {
                            portrait: None,
                            icon: None,
                            action_icon: Some(ActionIcon::ClaimHeroRune { rune, possible }),
                            caption: "Claim".into(),
                            tip: self.rune_place_tip(rune, test),
                            enabled: !rune || possible,
                            alerts: Vec::new(),
                            ext: Some(sf_ui::tipdata::rts::CLAIM),
                            count: None,
                            action: if rune {
                                RtsAction::Claim
                            } else {
                                RtsAction::OpenRuneboard
                            },
                        }
                    })
                    .collect();
                return RtsView {
                    worker_row: None,
                    building: None,
                    // The stone's own model fills the detail view (0x00A31E20's monument draw;
                    // UI-01-R28-monsel-1), as the original shows it for an unclaimed stone.
                    building_kind: Some(self.world.engine_monument(m.kind)),
                    building_rev: 0,
                    picture: None,
                    level_word: String::new(),
                    title,
                    lines,
                    progress: None,
                    monument: None,
                    buttons,
                };
            }
            // A race monument shows the race's rune place, filled while the board holds a rune
            // of the race (0x00A4FBB0).
            return RtsView {
                worker_row: None,
                building: None,
                building_kind: Some(self.world.engine_monument(m.kind)),
                building_rev: 0,
                picture: None,
                level_word: String::new(),
                title,
                lines,
                progress: None,
                monument: None,
                buttons: vec![self.claim_button(w, player, m, test)],
            };
        }
        if m.owner != player {
            // A held stone: the original's window shows the holder and the slot's power pair
            // (0x00A4F7D0 reads 0x00755030/0x00755040) but offers no claim - its claim test
            // 0x006B8D60 answers 0 for an owned slot and the place button's state stays 0
            // (0x00A4FBB0 sets 5 only on a pass; 0x00A4EDD0 sends the claim from the enabled
            // state alone). The stone is emptied by blows (RTS-01-48) and then claimed.
            let mut lines = vec![
                "Held by another player".into(),
                format!("Power {}/{}", m.power, m.power_max),
            ];
            // The window's own line carries the last answer (the engine's info area), so a
            // refused command is not silent.
            if !self.rts.note.is_empty() {
                lines.push(self.rts.note.clone());
            }
            let mut button = self.claim_button(w, player, m, ClaimTest::TooFar);
            button.enabled = false;
            return RtsView {
                worker_row: None,
                building: None,
                building_kind: Some(self.world.engine_monument(m.kind)),
                building_rev: 0,
                picture: None,
                level_word: String::new(),
                title,
                lines,
                progress: None,
                monument: None,
                buttons: vec![button],
            };
        }
        let (power, max) = w.rts.power_of(player);
        if m.kind == HERO_MONUMENT {
            return self.hero_monument_view(w, player, m, title, power, max);
        }
        let race = w.monument_slot_race(m).unwrap_or(1);
        // The art (cues, busts, the window's race) is the engine race's: a faction that plays a
        // shipped race's tables wears that race's pictures (FACTION-01).
        let art_race = w.engine_race(race);
        let workers = m
            .queue
            .iter()
            .filter(|p| p.item == ProductionItem::Worker)
            .count();
        // The worker production shows the race's worker **rune** (UI-01-48: human 781); the
        // queue's worker rows show the race's bust (0x00A4E720, see [`QueueEntry`]).
        let worker_rune = w
            .rts
            .catalog
            .as_ref()
            .map(|c| c.worker_creature(race))
            .and_then(|creo| self.rts.texts.rune_item.get(&creo).copied());
        let worker_alerts = self.production_alerts(w, player, m, race, ProductionItem::Worker);
        let mut buttons = vec![RtsButton {
            portrait: None,
            icon: None,
            // The command row shows the race's own worker art
            // (`ui_btn_unit_<race>_worker_advanced_cue.msb`, 0x00A49760), not the rune item the
            // monument's queue and the rune board use (the owner's round-35 finding).
            action_icon: Some(ActionIcon::WorkerCue(art_race)),
            caption: if worker_rune.is_some() {
                String::new()
            } else {
                "Worker".into()
            },
            tip: "Produce a worker".into(),
            enabled: worker_alerts.is_empty(),
            alerts: worker_alerts,
            ext: None,
            count: Some(u16::try_from(workers).unwrap_or(u16::MAX)),
            action: RtsAction::QueueWorker,
        }];
        // The unit plans the player's board holds for the monument's race (RTS-01-17).
        if let Some(c) = w.rts.catalog.as_ref() {
            for unit in w.unit_plans(player, race) {
                let Some(def) = c.army.get(&unit) else {
                    continue;
                };
                let n = m
                    .queue
                    .iter()
                    .filter(|p| p.item == ProductionItem::Unit(unit))
                    .count();
                let name = self.rts.texts.units.get(&unit).cloned().unwrap_or_default();
                let alerts = self.production_alerts(w, player, m, race, ProductionItem::Unit(unit));
                buttons.push(RtsButton {
                    portrait: None,
                    icon: self.unit_icon(unit),
                    action_icon: None,
                    caption: name.chars().take(4).collect(),
                    tip: format!("{name} ({})", self.rts.texts.cost_text(&def.cost)),
                    enabled: alerts.is_empty(),
                    alerts,
                    ext: sf_ui::tipdata::unit_ext(unit),
                    count: Some(u16::try_from(n).unwrap_or(u16::MAX)),
                    action: RtsAction::QueueUnit(unit),
                });
            }
        }
        // The Abandon button (0x00A4F380 shows it on a race monument too) at the row's place 9,
        // when the worker and unit buttons leave that place free (`place_release`).
        sf_ui::rtspanel::place_release(
            &mut buttons,
            release_button(&self.rts.texts, m.owner == player),
        );
        // No rally button (owner decision, r60): the rally point is set by a right click on the
        // ground with the building selected (CUiMouseBehaviourSetRallyPoint, command 0xFD4).
        // The monument window (0x00A4AEE0): the race's workers and the side's army against
        // their caps, the rune power, the queue with the production in progress. A click on the
        // queue takes the last production back (no cancel button on the command row).
        let catalog = w.rts.catalog.clone();
        let worker_race = catalog
            .as_ref()
            .and_then(|c| c.race_for_creature(c.worker_creature(race), race))
            .filter(|r| *r != 0)
            .unwrap_or(race);
        let side = sf_game::rts::goods::side_of_race(worker_race);
        let queue = m
            .queue
            .iter()
            .map(|p| {
                let level = catalog
                    .as_ref()
                    .and_then(|c| c.creatures.get(&p.creo))
                    .map_or(1, |(level, _)| *level);
                match p.item {
                    ProductionItem::Worker => sf_ui::rtspanel::QueueEntry {
                        icon: None,
                        name: self
                            .rts
                            .texts
                            .creature_name
                            .get(&p.creo)
                            .cloned()
                            .unwrap_or_else(|| "Worker".into()),
                        level,
                        // A worker row shows the race's worker bust (the head the big cue,
                        // `ui_btn_race_<race>_cue_big`; a waiting place the small one), not the
                        // rune and not a render (0x00A4E720; UI-01-48).
                        portrait: None,
                        cue: Some(w.engine_race(worker_race)),
                    },
                    ProductionItem::Avatar(_) => sf_ui::rtspanel::QueueEntry {
                        icon: None,
                        name: w.player_name.clone(),
                        level: w.figure(p.figure).map_or(1, |f| f.level),
                        portrait: self.production_portrait(p.figure, 47),
                        cue: None,
                    },
                    ProductionItem::Hero(slot) => sf_ui::rtspanel::QueueEntry {
                        icon: w
                            .heroes
                            .board(player)
                            .heroes
                            .get(usize::from(slot))
                            .copied()
                            .filter(|i| *i != 0),
                        name: w
                            .heroes
                            .records
                            .get(&(player, slot))
                            .map(|r| r.name.clone())
                            .unwrap_or_default(),
                        level,
                        portrait: None,
                        cue: None,
                    },
                    ProductionItem::Unit(unit) => sf_ui::rtspanel::QueueEntry {
                        icon: self.unit_icon(unit),
                        name: self.rts.texts.units.get(&unit).cloned().unwrap_or_default(),
                        level,
                        portrait: None,
                        cue: None,
                    },
                }
            })
            .collect();
        let done = m.duration.saturating_sub(m.progress);
        let pct = (u32::from(done) * 100 / u32::from(m.duration.max(1))) as u8;
        RtsView {
            worker_row: None,
            building: None,
            building_kind: None,
            building_rev: 0,
            picture: None,
            level_word: String::new(),
            title: String::new(),
            lines: if self.rts.note.is_empty() {
                Vec::new()
            } else {
                vec![self.rts.note.clone()]
            },
            progress: None,
            buttons,
            monument: Some(sf_ui::rtspanel::MonumentPanel {
                kind: title,
                race: Some(art_race),
                // The game race the production commands run with (RTS-01-05): the tooltips read
                // the worker rune from it, not from the art race above.
                monument_race: Some(race),
                civilians: Some((
                    w.worker_count(player, worker_race),
                    w.worker_cap_of(player, worker_race),
                )),
                army: Some((w.army_count(player, side), w.army_cap_of(player, side))),
                power: power * 100 / max.max(1),
                queue,
                progress: if m.progress > 0 { pct } else { 0 },
            }),
        }
    }

    /// Why a monument production cannot be started now: the engine's queue test as the
    /// sentences the tooltip marks red (`0x006B9380` queue room, the worker/army cap, the
    /// required buildings of 2001, a producer for each cost good of `0x00702310`, and the cost
    /// of `0x00702237`). Empty while the production may be queued.
    fn production_alerts(
        &self,
        w: &World,
        player: u16,
        m: &sf_game::rts::Monument,
        monument_race: u8,
        item: ProductionItem,
    ) -> Vec<String> {
        use sf_game::rts::monument::{unit_extra_ticks, MAX_QUEUE};
        if m.queue.len() >= MAX_QUEUE {
            return vec!["The queue is full".into()];
        }
        let Some(c) = w.rts.catalog.as_ref() else {
            return Vec::new();
        };
        let rune_creature = c.worker_creature(monument_race);
        let worker_race = c
            .race_for_creature(rune_creature, monument_race)
            .filter(|r| *r != 0)
            .unwrap_or(monument_race);
        match item {
            ProductionItem::Worker => {
                if w.worker_count(player, worker_race) >= w.worker_cap_of(player, worker_race) {
                    return vec!["The race's workers are at their cap".into()];
                }
                Vec::new()
            }
            ProductionItem::Unit(unit) => {
                let Some(def) = c.army.get(&unit) else {
                    return vec!["Unknown unit".into()];
                };
                let race = c
                    .race_for_creature(def.creo_id, monument_race)
                    .filter(|r| *r != 0)
                    .unwrap_or(worker_race);
                let side = sf_game::rts::goods::side_of_race(race);
                let mut alerts = Vec::new();
                if w.army_count(player, side) >= w.army_cap_of(player, side) {
                    alerts.push("The army is at its cap".into());
                }
                // Developer tool (docs/DEVMENU.md): the waived requirements raise no alert, so the
                // entry shows enabled exactly when `queue_production` accepts it.
                let ignore = w.rts.dev_ignore_requirements.contains(&player);
                for &b in def.requires.iter().filter(|_| !ignore) {
                    let have =
                        w.rts.records.values().any(|r| {
                            r.owner == player && u16::from(r.kind) == b && r.is_complete()
                        });
                    if !have {
                        if let Ok(kind) = u8::try_from(b) {
                            alerts.push(format!("Needs {}", self.rts.texts.building(kind)));
                        }
                    }
                }
                if !ignore
                    && unit_extra_ticks(race, &def.cost, |k| w.producers(player, race, k)).is_none()
                {
                    // UI-01-131 (W1): the line names the building whose worker is missing.
                    alerts.push(self.no_producer_text(w, player, race, &def.cost));
                }
                let stock = w.rts.stocks.get(player);
                for (good, need) in def.cost.iter().take(4) {
                    let have = stock.amount(side, *good);
                    if have < u32::from(*need) {
                        alerts.push(format!("{}: {have}/{}", self.rts.texts.good(*good), need));
                    }
                }
                alerts
            }
            ProductionItem::Hero(_) | ProductionItem::Avatar(_) => Vec::new(),
        }
    }
}

/// The hero monument's object type (chunk 2050 `0x309`, "Hero" monument; RTS-01-04).
const HERO_MONUMENT: u16 = 0x309;

/// The monument's Abandon button (`<Ctrl>btnRelease`, UI-01-118): enabled only while the player
/// owns the monument (0x00A4FBB0).
fn release_button(texts: &RtsTexts, owned: bool) -> RtsButton {
    RtsButton {
        portrait: None,
        icon: None,
        action_icon: Some(ActionIcon::ReleaseMonument),
        caption: "Abandon".into(),
        tip: texts.hint(HINT_RELEASE),
        enabled: owned,
        alerts: if owned {
            Vec::new()
        } else {
            vec!["The monument is not yours".into()]
        },
        // The warning that the last monument takes its units with it.
        ext: Some(sf_ui::tipdata::rts::RELEASE),
        count: None,
        action: RtsAction::ReleaseMonument,
    }
}

/// The building window's destroy button (0x00A49760, RTS-01-98): the row's place 9, the
/// install's `ui_btn_bottom_delete_building` picture, hint text 4553.
fn destroy_button(texts: &RtsTexts) -> RtsButton {
    RtsButton {
        portrait: None,
        icon: None,
        action_icon: Some(ActionIcon::DestroyBuilding),
        caption: "Destroy".into(),
        tip: texts.destroy_tip.clone(),
        enabled: true,
        alerts: Vec::new(),
        ext: None,
        count: None,
        action: RtsAction::DestroyBuilding,
    }
}

impl Game {
    /// A bindstone's window (0x00A4AEE0's bindstone branch, updated by 0x00A4FBB0): the Bind button
    /// (`<Ctrl>btnBindpoint`, art `ui_btn_bottom_bindmonument`) and the Travel button
    /// (`<Ctrl>btnTravel`, art `ui_btn_bottom_travelmonument`). Both want the living avatar within
    /// 10 cells of the stone; Travel also wants the stone to be the player's, Bind asks for no
    /// owner (CAMPAIGN-01-13/-14).
    fn bindstone_view(
        &self,
        w: &World,
        player: u16,
        title: String,
        m: &sf_game::rts::Monument,
    ) -> RtsView {
        let near = self.bind_possible(w, player, m);
        let [bind_tip, travel_tip, too_far] = &self.rts.texts.bindstone;
        let word = |text: &String, fallback: &str| {
            if text.is_empty() {
                fallback.to_string()
            } else {
                text.clone()
            }
        };
        let button = |icon, caption: &str, tip: String, ext: u16, enabled, action| RtsButton {
            portrait: None,
            icon: None,
            action_icon: Some(icon),
            caption: caption.into(),
            tip,
            enabled,
            alerts: if near {
                Vec::new()
            } else {
                vec![word(too_far, "The hero is too far from the bindstone")]
            },
            // The button carries the original's extended tooltip; out of reach both
            // buttons name that (`BIND_TOO_FAR`, 0x114; UI-01-363).
            ext: Some(if near {
                ext
            } else {
                sf_ui::tipdata::rts::BIND_TOO_FAR
            }),
            count: None,
            action,
        };
        RtsView {
            worker_row: None,
            building: None,
            // The bindstone's own model fills the detail view (0x00A31E20's monument draw;
            // UI-01-R28-monsel-1): the install ships no `ui_cnt_monument_*` for it, so the
            // stone's picture is the rendered model (Screenshots/original_bindstone.png).
            building_kind: Some(self.world.engine_monument(m.kind)),
            building_rev: 0,
            picture: None,
            level_word: String::new(),
            title,
            lines: vec!["The Order's bindstones".into()],
            progress: None,
            buttons: vec![
                button(
                    ActionIcon::BindPoint,
                    "Bind",
                    word(bind_tip, "Bind the hero to this stone"),
                    sf_ui::tipdata::rts::BIND,
                    near,
                    RtsAction::BindStone,
                ),
                button(
                    ActionIcon::Travel,
                    "Travel",
                    word(travel_tip, "Travel to a bind point"),
                    sf_ui::tipdata::rts::TRAVEL,
                    near && m.owner == player,
                    RtsAction::BindPoints,
                ),
            ],
            monument: None,
        }
    }

    /// A claimed hero monument (0x00A4FBB0, panel type 6): five buttons, one per hero slot of
    /// the rune board, each showing the rune on it; a button is enabled while a rune lies there
    /// and its hero is not summoned (the player's hero slot is 0). No worker or unit buttons.
    fn hero_monument_view(
        &self,
        w: &World,
        player: u16,
        m: &sf_game::rts::Monument,
        title: String,
        power: u32,
        max: u32,
    ) -> RtsView {
        let board = w.heroes.board(player);
        let room = m.queue.len() < sf_game::rts::monument::MAX_QUEUE;
        let mut buttons: Vec<RtsButton> = (0..sf_game::heroes::HERO_SLOTS as u8)
            .map(|slot| {
                let item = board.heroes.get(usize::from(slot)).copied().unwrap_or(0);
                let record = w.heroes.records.get(&(player, slot));
                let summoned = w.summoned_hero(player, slot).is_some();
                let mut alerts = Vec::new();
                if item == 0 {
                    alerts.push("No rune on this place of the rune board".into());
                } else if summoned {
                    alerts.push("This hero is already summoned".into());
                } else if !room {
                    alerts.push("The queue is full".into());
                }
                // The button greys when there is no hero on the place (r63, item 18) and, as
                // 0x00A4FBB0 reads it (r66), while the place's hero is out; a full queue is
                // answered by the summon itself (0x006261B0's failure message).
                // The hero's own face on the knot-work background; an empty place shows
                // `ui_btn_rune_slot_hero_empty` (0x00A4FBB0).
                let portrait = self.hero_slot_portrait(player, slot, sf_ui::bust::PORTRAIT_CELL);
                RtsButton {
                    portrait: portrait.clone(),
                    action_icon: (item == 0).then_some(ActionIcon::HeroEmpty),
                    icon: (item != 0 && portrait.is_none()).then_some(item),
                    caption: if item == 0 { "-".into() } else { "Hero".into() },
                    tip: record.map_or_else(
                        || self.rts.texts.runeboard_tip.clone(),
                        |r| format!("{} (level {})", r.name, r.level),
                    ),
                    // 0x00A4FBB0 enables a place that holds a rune only while its hero is not
                    // out (the player record's hero place figure is 0, UI-01-114). An empty
                    // place is never disabled: its click opens the rune board (0x00A4EDD0, code
                    // nibble 1 -> the owner callback; hint 0x11DA).
                    enabled: item == 0 || (w.can_summon_hero(player, slot) && !summoned),
                    alerts: if item == 0 { Vec::new() } else { alerts },
                    ext: None,
                    count: None,
                    action: if item == 0 {
                        RtsAction::OpenRuneboard
                    } else {
                        RtsAction::SummonHero(slot)
                    },
                }
            })
            .collect();
        // The Abandon button (`<Ctrl>btnRelease`, UI-01-118): 0x00A4F380 shows it on the hero
        // monument (and on a race monument), 0x00A4FBB0 enables it only while the player owns the
        // monument. It stands at its own place, the row's last (x 647, 0x00A4AEE0).
        sf_ui::rtspanel::place_release(
            &mut buttons,
            release_button(&self.rts.texts, m.owner == player),
        );
        let queue = m
            .queue
            .iter()
            .map(|p| {
                let (slot, name, level) = match p.item {
                    ProductionItem::Hero(slot) => {
                        let r = w.heroes.records.get(&(player, slot));
                        (
                            Some(slot),
                            r.map(|r| r.name.clone()).unwrap_or_default(),
                            r.map_or(1, |r| r.level),
                        )
                    }
                    _ => (None, String::new(), 1),
                };
                sf_ui::rtspanel::QueueEntry {
                    icon: slot
                        .and_then(|s| board.heroes.get(usize::from(s)).copied())
                        .filter(|i| *i != 0),
                    name,
                    level,
                    // The summoned hero's own face while it waits inside (0x00A4AEE0 draws the
                    // production's picture; for a hero that is its portrait, not the rune).
                    // The portrait is the hero's record-dressed face (0x00A4FBB0): the hidden
                    // production figure's live model is the monument's placeholder and showed
                    // as a silver statue (the owner's round-47 finding, item 8).
                    portrait: matches!(p.item, ProductionItem::Hero(_))
                        .then(|| {
                            slot.and_then(|s| {
                                self.hero_slot_portrait(player, s, sf_ui::bust::PORTRAIT_CELL)
                            })
                            .or_else(|| self.production_portrait(p.figure, 47))
                        })
                        .flatten(),
                    cue: None,
                }
            })
            .collect();
        let done = m.duration.saturating_sub(m.progress);
        let pct = (u32::from(done) * 100 / u32::from(m.duration.max(1))) as u8;
        RtsView {
            worker_row: None,
            building: None,
            building_kind: None,
            building_rev: 0,
            picture: None,
            level_word: String::new(),
            title: String::new(),
            lines: if self.rts.note.is_empty() {
                Vec::new()
            } else {
                vec![self.rts.note.clone()]
            },
            progress: None,
            buttons,
            monument: Some(sf_ui::rtspanel::MonumentPanel {
                kind: title,
                race: w.monument_slot_race(m).map(|r| w.engine_race(r)),
                monument_race: w.monument_slot_race(m),
                civilians: None,
                army: None,
                power: power * 100 / max.max(1),
                queue,
                progress: if m.progress > 0 { pct } else { 0 },
            }),
        }
    }
}

pub(super) fn summon_text(why: sf_game::heroes::SummonError) -> &'static str {
    use sf_game::heroes::SummonError as E;
    match why {
        E::QueueFull => "The monument's queue is full",
        E::NoRune => "No hero rune lies on that place of the rune board",
        E::AlreadySummoned => "This hero is already summoned",
        E::NotOwner | E::NoSuchMonument | E::NoFreeSlot => "The monument cannot summon it",
    }
}

pub(super) fn rally_text(why: sf_game::rts::RallyError) -> &'static str {
    use sf_game::rts::RallyError as E;
    match why {
        E::NotOwner | E::NoSuchMonument => "This is not your monument",
        E::Bindstone => "A bindstone takes no rally point",
        E::OtherSector => "The rally point must lie in the monument's own sector",
        E::NoSuchFigure => "The rally flag needs one of your own units",
    }
}

/// The characters one line of the monument's 166-wide detail window holds (its own hint "right
/// click with the hero" is the longest that fits; the window does not wrap).
const REFUSAL_CHARS: usize = 25;

/// The answer of the claim test the monument window draws (0x006B8D60; the original's states 1, 2
/// and 5).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum ClaimTest {
    TooFar,
    EnemiesNear,
    Passed,
}

pub(super) fn queue_text(why: sf_game::rts::QueueError) -> &'static str {
    use sf_game::rts::QueueError as E;
    match why {
        E::QueueFull => "The monument's queue is full",
        E::TooManyWorkers => "No more workers: build a headquarters",
        E::ArmyFull => "No more units at this army level",
        E::MissingBuilding => "Another building must stand first",
        E::NoProducer => "No worker produces the goods for this unit",
        E::CannotAfford => "Not enough resources",
        E::NotOwner | E::NoSuchMonument | E::UnknownUnit | E::NoFreeSlot => {
            "The monument cannot produce it"
        }
    }
}

/// The success sample of the player's gather click, by deposit kind (`SOUND-01-41`):
/// the engine's cursor behaviours run their own success/failed pair when a valid target posts the
/// order - `CUiMouseBehaviourCutTree` (`ui_cut_tree_success.wav`), `CUiMouseBehaviourCrushStone`
/// (`0x00A396B0`, `ui_crush_stone_success.wav`) and `CUiMouseBehaviourCollectIron`
/// (`0x00A39600`, `ui_collect_iron_success.wav`, the family every mine uses). A delivery plays
/// no cue of its own (SOUND-01-6).
fn gather_click_cue(resource: Resource) -> sf_sound::UiCue {
    match resource {
        Resource::Tree => sf_sound::UiCue::CutTreeSuccess,
        Resource::Stone => sf_sound::UiCue::CrushStoneSuccess,
        Resource::Iron => sf_sound::UiCue::CollectIronSuccess,
    }
}

fn place_text(why: sf_game::rts::PlaceError) -> &'static str {
    use sf_game::rts::PlaceError as E;
    match why {
        E::Blocked => "The building does not fit there",
        E::CannotAfford => "Not enough resources",
        E::MissingBuilding => "Another building must stand first",
        E::NoBuilder => "No selected worker can reach the site",
        E::UnknownBuilding => "Unknown building",
        E::TableFull => "No more buildings",
    }
}

/// The refusal line of a placement: a site that does not fit names what is in the way (the
/// footprint test's reason, `World::site_blocker`), so the player is not left guessing (F11).
fn refusal_text(why: sf_game::rts::PlaceError, blocker: Option<&str>) -> String {
    match (why, blocker) {
        (sf_game::rts::PlaceError::Blocked, Some(reason)) => {
            format!("{} ({reason})", place_text(why))
        }
        _ => place_text(why).to_string(),
    }
}

/// Forget the buildings that are gone (no record, or the owner cleared): their table index is
/// free for the next placement, which must be drawn as a new building.
fn prune_drawn(drawn: &mut Vec<u16>, records: &BTreeMap<u16, sf_game::rts::BuildingRecord>) {
    drawn.retain(|i| records.get(i).is_some_and(|r| r.owner != 0));
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod word_tests {
    use super::StateWords;

    /// The rows as the shipped table has them, German (language 0).
    #[test]
    fn the_state_lines_speak_the_text_language() {
        let german = [
            (0x1137, "Lebenspunkte"),
            (0x195B, "Im Aufbau"),
            (20117, "Anzahl Arbeiter"),
            (0x11C5, "Menge"),
            (24191, "Aufwertung im Gang"),
        ]
        .map(|(id, t)| (id, t.to_string()))
        .into();
        let w = StateWords::from_texts(&german);
        assert_eq!(w.life_line(120, 400), "Lebenspunkte: 120/400");
        assert_eq!(w.building_line(35), "Im Aufbau: 35%");
        assert_eq!(w.workers_line(1, 3), "Anzahl Arbeiter: 1/3");
        assert_eq!(w.amount_line(50), "Menge: 50");
        assert_eq!(w.upgrading_line("Titan"), "Aufwertung im Gang: Titan");
        assert_eq!(
            StateWords::default().building_line(1),
            "Under construction: 1%"
        );
    }

    /// The install's own table carries every row, in English and in German.
    #[test]
    fn the_install_has_the_state_words() {
        let Some(install) = std::env::var_os("SPELLFORCE_INSTALL").map(std::path::PathBuf::from)
        else {
            eprintln!("skip: SPELLFORCE_INSTALL is not set");
            return;
        };
        let db = sf_data::Database::load(&install.join("data").join("GameData.cff")).unwrap();
        let english = StateWords::from_texts(&db.text_map(1));
        assert_eq!(english, StateWords::default());
        let german = StateWords::from_texts(&db.text_map(0));
        assert_eq!(german.life, "Lebenspunkte");
        assert_eq!(german.building, "Im Aufbau");
        assert_eq!(german.workers, "Anzahl Arbeiter");
        assert_eq!(german.amount, "Menge");
        assert_eq!(german.upgrading, "Aufwertung im Gang");
    }

    /// The bindstone window's three lines come from the extended tooltip rows and the UI hint
    /// rows, never from the plain text rows whose ids collide with `0x17D`, `0x17C` and `0x114`.
    #[test]
    fn the_bindstone_hints_come_from_their_own_rows() {
        let Some(install) = std::env::var_os("SPELLFORCE_INSTALL").map(std::path::PathBuf::from)
        else {
            eprintln!("skip: SPELLFORCE_INSTALL is not set");
            return;
        };
        let db = sf_data::Database::load(&install.join("data").join("GameData.cff")).unwrap();
        for language in [1u8, 0u8] {
            let texts = super::RtsTexts::from_database_in(&db, language);
            let [bind_text, travel_text, too_far_text] = &texts.bindstone;
            let plain = db.text_map(language);
            // The short bind and travel hints come from chunk 2058 (UI string -> StringID ->
            // text row); the too-far line comes from the chunk-2059 extended row 0x114.
            let ui_row = |id: u16| -> String {
                let table = db.table(2058).unwrap();
                table
                    .iter()
                    .find_map(|r| {
                        (r.u16("ID") == Some(id)).then(|| {
                            r.u16("StringID")
                                .and_then(|s| plain.get(&s))
                                .cloned()
                                .unwrap_or_default()
                        })
                    })
                    .unwrap()
            };
            let extended_row = |id: u16| -> String {
                let table = db.table(2059).unwrap();
                table
                    .iter()
                    .find_map(|r| {
                        (r.u16("ID") == Some(id)).then(|| {
                            r.u16("TextStringId")
                                .and_then(|s| plain.get(&s))
                                .cloned()
                                .unwrap_or_default()
                        })
                    })
                    .unwrap()
            };
            let expected_bind = ui_row(super::HINT_BIND);
            let expected_travel = ui_row(super::HINT_TRAVEL);
            let expected_too_far = extended_row(sf_ui::tipdata::rts::BIND_TOO_FAR);
            eprintln!(
                "language {language}: Bind {bind_text:?}, Travel {travel_text:?}, too far {too_far_text:?}"
            );
            let plain_bind = plain.get(&0x17d).cloned().unwrap_or_default();
            let plain_travel = plain.get(&0x17c).cloned().unwrap_or_default();
            let plain_too_far = plain.get(&0x114).cloned().unwrap_or_default();
            assert_eq!(bind_text, &expected_bind);
            assert_eq!(travel_text, &expected_travel);
            assert_eq!(too_far_text, &expected_too_far);
            assert_ne!(bind_text, &plain_bind, "not the plain 0x17D row");
            assert_ne!(travel_text, &plain_travel, "not the plain 0x17C row");
            assert_ne!(too_far_text, &plain_too_far, "not the plain 0x114 row");
            assert!(plain.contains_key(&0x17d));
            assert!(plain.contains_key(&0x17c));
            assert!(plain.contains_key(&0x114));
        }
    }
}

#[cfg(test)]
mod drawn_tests {
    use super::*;

    #[test]
    fn a_site_that_does_not_fit_names_what_is_in_the_way() {
        use sf_game::rts::PlaceError as E;
        assert_eq!(
            refusal_text(E::Blocked, Some("an object")),
            "The building does not fit there (an object)"
        );
        assert_eq!(
            refusal_text(E::Blocked, None),
            "The building does not fit there"
        );
        assert_eq!(
            refusal_text(E::NoBuilder, Some("an object")),
            "No selected worker can reach the site"
        );
    }

    #[test]
    fn a_reused_building_index_is_drawn_again() {
        let mut records = BTreeMap::new();
        let rec = sf_game::rts::BuildingRecord {
            owner: 1,
            ..Default::default()
        };
        records.insert(3u16, rec.clone());
        let mut drawn = vec![3u16];
        prune_drawn(&mut drawn, &records);
        assert_eq!(drawn, vec![3]);
        // Fallen (owner cleared), then torn down.
        if let Some(r) = records.get_mut(&3) {
            r.owner = 0;
        }
        prune_drawn(&mut drawn, &records);
        assert!(drawn.is_empty());
        records.remove(&3);
        records.insert(3, rec);
        prune_drawn(&mut drawn, &records);
        let fresh: Vec<_> = records.keys().filter(|i| !drawn.contains(i)).collect();
        assert_eq!(fresh, vec![&3]);
    }
}

#[cfg(test)]
mod waypoint_tests {
    use super::waypoint_flags;
    use sf_game::job::{job_flags, JobId, JobRecord};
    use sf_game::stance::Route;
    use sf_game::{Cell, Figure};

    fn walk(x: u16, y: u16) -> JobRecord {
        JobRecord {
            id: JobId::GOTO,
            walk_to: (x, y),
            ..JobRecord::default()
        }
    }

    #[test]
    fn a_shift_chain_shows_every_mark_until_its_last_leg() {
        let mut f = Figure::default();
        let mut memory = Vec::new();
        // One walk: an ordinary goto, no list.
        f.job = walk(10, 10);
        assert!(waypoint_flags(&f, &mut memory).is_empty());
        // Two more marks queued behind it: all three.
        f.order_queue.push_back(walk(12, 10));
        f.order_queue.push_back(walk(14, 10));
        let all = vec![Cell::new(10, 10), Cell::new(12, 10), Cell::new(14, 10)];
        assert_eq!(waypoint_flags(&f, &mut memory), all);
        // The first mark reached, the second walked to: the first still stands.
        f.job = f.order_queue.pop_front().unwrap_or_default();
        assert_eq!(waypoint_flags(&f, &mut memory), all);
        // A mark added behind the chain joins it.
        f.order_queue.push_back(walk(16, 10));
        let mut four = all.clone();
        four.push(Cell::new(16, 10));
        assert_eq!(waypoint_flags(&f, &mut memory), four);
        // The walk to the last mark: the engine's vector is empty.
        f.order_queue.clear();
        f.job = walk(16, 10);
        assert!(waypoint_flags(&f, &mut memory).is_empty());
        assert!(memory.is_empty());
    }

    #[test]
    fn a_pending_order_counts_as_the_walk_in_force() {
        let mut f = Figure::default();
        let mut memory = Vec::new();
        f.next_job = JobRecord {
            flags: job_flags::MANUAL_JOB_CHANGE,
            ..walk(3, 4)
        };
        f.order_queue.push_back(walk(5, 6));
        assert_eq!(
            waypoint_flags(&f, &mut memory),
            vec![Cell::new(3, 4), Cell::new(5, 6)]
        );
    }

    #[test]
    fn a_patrol_keeps_its_points_and_a_route_on_its_last_leg_shows_none() {
        let mut f = Figure::default();
        let mut memory = Vec::new();
        let points = vec![Cell::new(1, 1), Cell::new(9, 9)];
        f.route = Some(Route {
            points: points.clone(),
            next: 1,
            patrol: true,
        });
        assert_eq!(waypoint_flags(&f, &mut memory), points);
        f.route = Some(Route {
            points: points.clone(),
            next: 0,
            patrol: false,
        });
        assert_eq!(waypoint_flags(&f, &mut memory), points);
        f.route = Some(Route {
            points,
            next: 1,
            patrol: false,
        });
        assert!(waypoint_flags(&f, &mut memory).is_empty());
    }
}

/// O5-32: a click on the ground inside a portal's ring picks the portal even where the drawn
/// model is not under the pointer (the state of 5f534c9db, which made the model the only hit).
#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used)]
mod portal_pick_tests {
    use super::*;
    use sf_game::{JobTable, MapGrid, PortalObject, World};

    fn game_with_portal() -> Game {
        let mut world = World::new(MapGrid::flat(64), JobTable::from_millis(&[]));
        world.portals.push(PortalObject {
            cell: Cell::new(32, 32),
            angle: 0,
            portal_id: 1117,
        });
        let live = sf_render::build_live_scene(&world, None).unwrap();
        Game::new(world, live, 1, false)
    }

    #[test]
    fn portal_ring_matches_the_renderers_cell() {
        assert_eq!(
            sf_game::campaign::PORTAL_RING_CELLS,
            PORTAL_PICK_RADIUS / sf_render::std_camera::CELL_SIZE
        );
    }

    #[test]
    fn a_click_inside_the_ring_but_off_the_model_picks_the_portal() {
        let mut game = game_with_portal();
        // The pointer sits in a corner of the window, far from the model's screen box.
        game.cursor = Some((1.0, 1.0));
        assert_eq!(game.portal_under(Cell::new(33, 33)), Some(0));
        assert_eq!(game.portal_under(Cell::new(34, 32)), Some(0));
        // Outside the ring (2.86 cells) nothing is picked.
        assert_eq!(game.portal_under(Cell::new(36, 32)), None);
    }

    /// The gather click's success sample is the deposit's own (SOUND-01-41): the
    /// tree, stone and mine behaviours each have their pair; the click is one sample, not one
    /// per worker.
    #[test]
    fn a_gather_click_plays_the_success_sample_of_its_deposit() {
        assert_eq!(
            gather_click_cue(Resource::Tree).name(),
            "ui_cut_tree_success.wav"
        );
        assert_eq!(
            gather_click_cue(Resource::Stone).name(),
            "ui_crush_stone_success.wav"
        );
        assert_eq!(
            gather_click_cue(Resource::Iron).name(),
            "ui_collect_iron_success.wav"
        );
        assert_ne!(
            gather_click_cue(Resource::Tree),
            gather_click_cue(Resource::Stone),
            "the three behaviours do not share one sample"
        );
    }
}
