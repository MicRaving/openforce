// SPDX-License-Identifier: GPL-3.0-or-later
//! Map progression: a campaign's maps as nodes, its portals as links, the start map, the
//! conditions that unlock a link, and the check (round 70, `docs/spec/EDITOR-CAMPAIGN.md` 3).
//!
//! The original has no "unlock" field on a portal. A link is closed the way the shipped maps
//! close theirs: a **scripted gate** stands in the way to the portal and opens when its script's
//! conditions hold (`OnPortalEvent`, `GdsGlobalEventSystem.lua`; Liannon's Eloni portal is
//! guarded by the `PortalKeep` gate with script id 3132, `script/p1/n3132.lua`, which opens on a
//! player flag the quest sets). A gate is a map object (chunk `0x1D`) whose script id
//! (`SCRIPT-01-30` 4b) loads `script/p<platform>/n<id>.lua`; `OnPortalEvent` closes it at load
//! (`ChangeObject` to the type's closed object) and opens it once `OpenConditions` hold.
//!
//! So a lock is written as: the gate nearest the portal (or a new `PortalKeep` beside it), a
//! script id for it, and its script with `OpenConditions = { QuestState{.., State =
//! StateSolved}, AvatarLevel{Level} }`. The lock's settings travel as one comment line of that
//! script (`-- @openforce-lock {json}`), so the view reads them back.

use std::collections::{BTreeMap, BTreeSet, VecDeque};
use std::path::PathBuf;

use serde::{Deserialize, Serialize};

use crate::campaign::chain::Chain;
use crate::campaign::data::CampaignData;
use crate::campaign::link::{self, MapObjectFact};

/// One gate family of `OnPortalEvent` (`GdsGlobalEventSystem.lua` 1249-1261): the Lua name,
/// what the form calls it, its open and closed object types and its range.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct GateType {
    pub lua: &'static str,
    pub label: &'static str,
    pub open: u16,
    pub closed: u16,
    pub range: u16,
}

/// The gate families, as `GdsGlobalEventSystem.lua` defines them.
pub const GATES: [GateType; 13] = [
    gate("StadtTor", "Town gate (large)", 2014, 2114, 8),
    gate("PortalKeep", "Portal keep gate", 2024, 2013, 6),
    gate("SteinTorGross", "Stone gate (large)", 2162, 2141, 8),
    gate("SteinTorKlein", "Stone gate (small)", 2163, 2142, 6),
    gate("ElfenTor", "Elven gate", 2584, 2583, 8),
    gate("DunkelelfenTor", "Dark elf gate", 2603, 2602, 8),
    gate("PalisadenTor", "Palisade gate", 2608, 2607, 8),
    gate("FeuerelfenTor", "Fire elf gate", 2756, 2772, 8),
    gate("InnenTor", "Indoor gate", 3072, 3071, 8),
    gate("EmpyriaTor", "Empyria gate", 3014, 3022, 8),
    gate("MetallTorGross", "Metal fence gate (large)", 3159, 3158, 8),
    gate("MetallTorKlein", "Metal fence gate", 3161, 3160, 8),
    gate("MetallTorWinzig", "Metal fence gate (small)", 3241, 3240, 8),
];

const fn gate(
    lua: &'static str,
    label: &'static str,
    open: u16,
    closed: u16,
    range: u16,
) -> GateType {
    GateType {
        lua,
        label,
        open,
        closed,
        range,
    }
}

/// The gate family an object type belongs to (open or closed).
pub fn gate_of(object: u16) -> Option<GateType> {
    GATES
        .iter()
        .copied()
        .find(|g| g.open == object || g.closed == object)
}

/// The gate family by its Lua name.
pub fn gate_named(lua: &str) -> Option<GateType> {
    GATES.iter().copied().find(|g| g.lua == lua)
}

/// How far from a portal a gate is taken as that portal's (cells, Chebyshev).
pub const GATE_REACH: u16 = 10;
/// The first script id the editor hands a new gate (above the shipped maps' NPC ids).
pub const FIRST_SCRIPT_ID: u16 = 62000;
/// The lock line's prefix in a gate script.
pub const LOCK_PREFIX: &str = "-- @openforce-lock ";

/// What opens a link.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Lock {
    /// The quest that must be solved (0: none).
    pub quest: u32,
    /// The avatar's level at least (0: none).
    pub level: u8,
}

impl Lock {
    pub fn is_open(&self) -> bool {
        self.quest == 0 && self.level == 0
    }

    /// The words the map view writes on a link.
    pub fn describe(&self, quest_name: impl Fn(u32) -> String) -> String {
        let mut parts = Vec::new();
        if self.quest != 0 {
            parts.push(format!("when \"{}\" is solved", quest_name(self.quest)));
        }
        if self.level != 0 {
            parts.push(format!("at hero level {}", self.level));
        }
        if parts.is_empty() {
            "always open".to_string()
        } else {
            parts.join(" and ")
        }
    }

    /// The gate's `OpenConditions` (empty: the gate opens for an approaching player unit).
    pub fn conditions(&self) -> Vec<String> {
        let mut out = Vec::new();
        if self.quest != 0 {
            out.push(format!(
                "QuestState{{QuestId = {}, State = StateSolved, UpdateInterval = 10}}",
                self.quest
            ));
        }
        if self.level != 0 {
            out.push(format!(
                "AvatarLevel{{Level = {}, UpdateInterval = 10}}",
                self.level
            ));
        }
        out
    }
}

/// The gate of a link.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct GateInfo {
    pub cell: (u16, u16),
    pub object: u16,
    pub kind: GateType,
    /// The gate's script id (0: none yet).
    pub script: u16,
    /// The lock the editor wrote into the gate's script; `None` for a gate whose script the
    /// editor did not write (a shipped one) or that has none.
    pub lock: Option<Lock>,
    /// The gate has a script of its own (shipped or written).
    pub scripted: bool,
    /// For a locked gate: the cells where a walk from the map's entries reaches the portal with
    /// the gate closed (`None`: the gate closes the way, or the gate is not locked or the map
    /// was not read). See [`gate_leak`].
    pub leak: Option<Vec<(u16, u16)>>,
}

impl GateInfo {
    /// Whether the gate is meant to stay closed for a while: a lock with a condition, or a
    /// script of the map's own (a shipped gate opens on its script's conditions).
    pub fn locks(&self) -> bool {
        match &self.lock {
            Some(lock) => !lock.is_open(),
            None => self.scripted,
        }
    }
}

/// How close to a portal a walk must come to count as reaching it (cells, Chebyshev): the
/// portal object's own footprint blocks its cell, and the walker's portal goal stops beside it.
pub const PORTAL_NEAR: u16 = 2;
/// How far from the gate a leak's cells are reported (cells, Chebyshev).
pub const LEAK_REPORT: u16 = 12;
/// At most this many leak cells are named.
pub const LEAK_CELLS: usize = 8;

/// A walk on the game's grid (8 directions along the path bits, MAP-01-08: the bits the game's
/// pathing steps by) from the first of `from` that is passable (or a passable cell within 4 of
/// it) to any cell within [`PORTAL_NEAR`] of `to`. The cells of the shortest such walk, start
/// first; `None` when no entry reaches the portal.
pub fn walk_path(
    grid: &sf_game::MapGrid,
    from: &[(u16, u16)],
    to: (u16, u16),
) -> Option<Vec<(u16, u16)>> {
    use sf_game::{Cell, Direction};
    let size = grid.size();
    let index = |c: Cell| usize::from(c.y) * usize::from(size) + usize::from(c.x);
    let mut parent: Vec<u32> = vec![u32::MAX; usize::from(size) * usize::from(size)];
    let mut queue = VecDeque::new();
    for &(x, y) in from {
        let start = (0..=4u16).find_map(|r| {
            let (lx, ly) = (x.saturating_sub(r), y.saturating_sub(r));
            (ly..=y.saturating_add(r)).find_map(|cy| {
                (lx..=x.saturating_add(r))
                    .map(|cx| Cell::new(cx, cy))
                    .find(|c| c.x < size && c.y < size && grid.passable(*c))
            })
        });
        if let Some(c) = start {
            if let Some(slot) = parent.get_mut(index(c)) {
                if *slot == u32::MAX {
                    *slot = u32::try_from(index(c)).unwrap_or(u32::MAX - 1);
                    queue.push_back(c);
                }
            }
        }
    }
    while let Some(here) = queue.pop_front() {
        if chebyshev((here.x, here.y), to) <= PORTAL_NEAR {
            let mut path = vec![(here.x, here.y)];
            let mut at = index(here);
            for _ in 0..parent.len() {
                let Some(&p) = parent.get(at) else { break };
                let p = p as usize;
                if p == at {
                    break;
                }
                let (px, py) = (
                    u16::try_from(p % usize::from(size)).unwrap_or(0),
                    u16::try_from(p / usize::from(size)).unwrap_or(0),
                );
                path.push((px, py));
                at = p;
            }
            path.reverse();
            return Some(path);
        }
        for d in 0..8u8 {
            let direction = Direction::new(d);
            if !grid.can_step(here, direction) {
                continue;
            }
            let Some(next) = here.step(direction) else {
                continue;
            };
            if let Some(slot) = parent.get_mut(index(next)) {
                if *slot == u32::MAX {
                    *slot = u32::try_from(index(here)).unwrap_or(u32::MAX - 1);
                    queue.push_back(next);
                }
            }
        }
    }
    None
}

/// Where a walk slips past the gate: the stretch of the walk around its closest approach to the
/// gate (the closest cell and up to [`LEAK_SPAN`] steps before and after it, in walk order,
/// only cells within [`LEAK_REPORT`] of the gate), at most [`LEAK_CELLS`] cells.
pub fn leak_cells(path: &[(u16, u16)], gate: (u16, u16)) -> Vec<(u16, u16)> {
    let Some(closest) = path
        .iter()
        .enumerate()
        .min_by_key(|(i, c)| (chebyshev(**c, gate), *i))
        .map(|(i, _)| i)
    else {
        return Vec::new();
    };
    let lo = closest.saturating_sub(LEAK_SPAN);
    let hi = (closest + LEAK_SPAN + 1).min(path.len());
    path.get(lo..hi)
        .unwrap_or_default()
        .iter()
        .copied()
        .filter(|c| chebyshev(*c, gate) <= LEAK_REPORT)
        .take(LEAK_CELLS)
        .collect()
}

/// Steps of the walk named on each side of its closest approach to the gate.
pub const LEAK_SPAN: usize = 3;

/// Whether the gate closes the way: the map's walk grid built as the game builds it
/// (`MapGrid::from_map_with` with the game's footprint tables, MAP-01-07), with the gate object
/// stamped as its family's **closed** type (what `OnPortalEvent` sets at load), searched from
/// `entries` to the portal. `None` when no walk gets through; else the leak's cells.
pub fn gate_leak(
    doc: &sf_map::MapDocument,
    footprints: &sf_game::footprint::FootprintCatalog,
    gate: (u16, u16),
    kind: GateType,
    portal: (u16, u16),
    entries: &[(u16, u16)],
) -> Result<Option<Vec<(u16, u16)>>, String> {
    let mut doc = doc.clone();
    for o in doc
        .views
        .world_objects
        .iter_mut()
        .filter(|o| (o.id_low, o.id_high) == gate && gate_of(o.object_type).is_some())
    {
        o.object_type = kind.closed;
    }
    let grid = sf_game::MapGrid::from_map_with(&doc, Some(footprints))
        .map_err(|e| format!("the map's walk grid: {e}"))?;
    Ok(walk_path(&grid, entries, portal).map(|path| leak_cells(&path, gate)))
}

/// One map node.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Node {
    pub platform: u32,
    pub title: String,
    pub file: String,
    pub start: bool,
    pub missing_file: bool,
}

/// One link: a portal on `from` that leads to `to`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Link {
    pub from: u32,
    pub to: Option<u32>,
    pub portal_id: u16,
    pub cell: (u16, u16),
    pub gate: Option<GateInfo>,
}

/// One finding of the check.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Problem {
    pub platform: Option<u32>,
    pub error: bool,
    pub text: String,
}

/// The map flow's check as Problems-dock rows (UX-04). An adapter only: [`Progression::check`]
/// stays the one definition of what a campaign's map flow needs.
pub fn problems(problems: &[Problem]) -> Vec<crate::ui::problems::Problem> {
    use crate::ui::problems::{Jump, Problem as Row, Severity, Source};

    problems
        .iter()
        .map(|problem| {
            let severity = if problem.error {
                Severity::Error
            } else {
                Severity::Warning
            };
            let place = problem.platform.map_or_else(
                || "map flow".to_string(),
                |p| format!("map flow · platform {p}"),
            );
            let row = Row::new(severity, Source::Quest, place, problem.text.as_str());
            match problem.platform {
                Some(platform) => row.going_to(Jump::CampaignMap { platform }),
                None => row,
            }
        })
        .collect()
}

/// A campaign's progression.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Progression {
    pub campaign: String,
    pub start: Option<u32>,
    pub nodes: Vec<Node>,
    pub links: Vec<Link>,
}

impl Progression {
    /// Build from a chain whose maps were read (`Chain::read_all`); the gates are read from the
    /// map files and their scripts.
    pub fn build(data: &CampaignData, chain: &Chain) -> Progression {
        let start = chain.start();
        let nodes = chain
            .maps
            .iter()
            .map(|m| Node {
                platform: m.platform,
                title: m.title.clone(),
                file: m.file.clone(),
                start: Some(m.platform) == start,
                missing_file: m.missing_file,
            })
            .collect();
        let mut links = Vec::new();
        let mut docs: BTreeMap<u32, sf_map::MapDocument> = BTreeMap::new();
        for map in &chain.maps {
            let bytes = data
                .map_path(map.platform)
                .and_then(|p| crate::staged::read(&p))
                .unwrap_or_default();
            let objects = link::objects_of(&bytes).unwrap_or_default();
            if let Ok(doc) = sf_map::MapDocument::parse(&bytes) {
                docs.insert(map.platform, doc);
            }
            for portal in map.portals.iter().flatten() {
                if portal.is_self(map.platform) {
                    continue;
                }
                let gate = nearest_gate(&objects, portal.cell).map(|o| {
                    let script = read_gate_script(data, map.platform, o.script);
                    GateInfo {
                        cell: o.cell,
                        object: o.object,
                        kind: gate_of(o.object).unwrap_or(GATES[1]),
                        script: o.script,
                        lock: script.as_deref().and_then(read_lock),
                        scripted: script.is_some(),
                        leak: None,
                    }
                });
                links.push(Link {
                    from: map.platform,
                    to: portal.to_platform,
                    portal_id: portal.portal_id,
                    cell: portal.cell,
                    gate,
                });
            }
        }
        // The locked gates: does the closed gate cut every entry of its map off the portal?
        // A map's entries are its start points and the arrival cells of the portals that lead
        // into it, except from the map the link goes to (that arrival is the far side).
        let arrivals: Vec<(u32, u32, (u16, u16))> = links
            .iter()
            .filter_map(|l| {
                let row = data.portals.get(&l.portal_id)?;
                Some((l.from, l.to?, (row.x, row.y)))
            })
            .collect();
        for l in &mut links {
            let Some(doc) = docs.get(&l.from) else {
                continue;
            };
            let Some(gate) = l.gate.as_mut().filter(|g| g.locks()) else {
                continue;
            };
            let mut entries: Vec<(u16, u16)> = doc
                .views
                .start_points
                .iter()
                .map(|s| (s.w0, s.w1))
                .collect();
            entries.extend(
                arrivals
                    .iter()
                    .filter(|(from, to, _)| *to == l.from && Some(*from) != l.to)
                    .map(|(_, _, cell)| *cell),
            );
            if entries.is_empty() {
                continue;
            }
            gate.leak = gate_leak(
                doc,
                &data.footprints,
                gate.cell,
                gate.kind,
                l.cell,
                &entries,
            )
            .ok()
            .flatten();
        }
        Progression {
            campaign: chain.campaign.clone(),
            start,
            nodes,
            links,
        }
    }

    pub fn node(&self, platform: u32) -> Option<&Node> {
        self.nodes.iter().find(|n| n.platform == platform)
    }

    /// The maps the player can reach from the start (every link counted, locked or not: a lock
    /// opens during play).
    pub fn reachable(&self) -> BTreeSet<u32> {
        let mut seen = BTreeSet::new();
        let Some(start) = self.start else {
            return seen;
        };
        let mut todo = VecDeque::from([start]);
        while let Some(next) = todo.pop_front() {
            if !seen.insert(next) {
                continue;
            }
            for link in self.links.iter().filter(|l| l.from == next) {
                if let Some(to) = link.to {
                    if self.node(to).is_some() && !seen.contains(&to) {
                        todo.push_back(to);
                    }
                }
            }
        }
        seen
    }

    /// The columns of the map view: the start in column 0, every map one column right of the
    /// first map that leads to it (breadth first); the unreachable maps in a last column.
    pub fn columns(&self) -> Vec<Vec<u32>> {
        let mut depth: BTreeMap<u32, usize> = BTreeMap::new();
        if let Some(start) = self.start {
            let mut todo = VecDeque::from([(start, 0usize)]);
            while let Some((next, d)) = todo.pop_front() {
                if depth.contains_key(&next) || self.node(next).is_none() {
                    continue;
                }
                depth.insert(next, d);
                for link in self.links.iter().filter(|l| l.from == next) {
                    if let Some(to) = link.to {
                        todo.push_back((to, d + 1));
                    }
                }
            }
        }
        let columns = depth.values().copied().max().map_or(0, |d| d + 1);
        let mut out = vec![Vec::new(); columns];
        for node in &self.nodes {
            if let Some(column) = depth.get(&node.platform).and_then(|d| out.get_mut(*d)) {
                column.push(node.platform);
            }
        }
        let lost: Vec<u32> = self
            .nodes
            .iter()
            .map(|n| n.platform)
            .filter(|p| !depth.contains_key(p))
            .collect();
        if !lost.is_empty() {
            out.push(lost);
        }
        out
    }

    /// The check: maps no portal reaches, portals that lead nowhere, portal rows of the
    /// campaign's maps that no map's portal uses, missing map files, locks on unknown quests.
    /// `quests` holds every quest id the game and the mod's quest books know.
    pub fn check(&self, data: &CampaignData, quests: &BTreeSet<u32>) -> Vec<Problem> {
        let mut out = Vec::new();
        let Some(start) = self.start else {
            out.push(Problem {
                platform: None,
                error: true,
                text: "the campaign has no map".to_string(),
            });
            return out;
        };
        let reachable = self.reachable();
        for node in &self.nodes {
            if node.missing_file {
                out.push(Problem {
                    platform: Some(node.platform),
                    error: true,
                    text: format!("{}: the map file is missing", node.title),
                });
            }
            if !reachable.contains(&node.platform) {
                out.push(Problem {
                    platform: Some(node.platform),
                    error: true,
                    text: format!(
                        "{}: no portal leads here from the start map; the player can never reach it",
                        node.title
                    ),
                });
            }
            let exits = self
                .links
                .iter()
                .filter(|l| l.from == node.platform && l.to.is_some())
                .count();
            if exits == 0 && node.platform != start && self.nodes.len() > 1 {
                out.push(Problem {
                    platform: Some(node.platform),
                    error: false,
                    text: format!(
                        "{}: no portal leads on (fine for the last map; it needs an end)",
                        node.title
                    ),
                });
            }
        }
        for link in &self.links {
            let from = self
                .node(link.from)
                .map_or_else(|| link.from.to_string(), |n| n.title.clone());
            match link.to {
                None => out.push(Problem {
                    platform: Some(link.from),
                    error: true,
                    text: format!(
                        "{from}: the portal at {},{} has id {} which no portal row names; it leads nowhere",
                        link.cell.0, link.cell.1, link.portal_id
                    ),
                }),
                Some(to) if !data.platforms.contains_key(&to) => out.push(Problem {
                    platform: Some(link.from),
                    error: true,
                    text: format!(
                        "{from}: the portal at {},{} leads to platform {to}, which is no map",
                        link.cell.0, link.cell.1
                    ),
                }),
                _ => {}
            }
            if let Some((gate, leak)) = link
                .gate
                .as_ref()
                .and_then(|g| g.leak.as_ref().map(|leak| (g, leak)))
            {
                let cells: Vec<String> = leak.iter().map(|(x, y)| format!("{x},{y}")).collect();
                out.push(Problem {
                    platform: Some(link.from),
                    error: true,
                    text: format!(
                        "{from}: the gate at {},{} doesn't close the way to the portal at {},{}; with it closed the player still walks past at {}",
                        gate.cell.0,
                        gate.cell.1,
                        link.cell.0,
                        link.cell.1,
                        cells.join(" ")
                    ),
                });
            }
            if let Some(lock) = link.gate.as_ref().and_then(|g| g.lock.as_ref()) {
                if lock.quest != 0 && !quests.contains(&lock.quest) {
                    out.push(Problem {
                        platform: Some(link.from),
                        error: true,
                        text: format!(
                            "{from}: the gate waits for quest {}, which no quest table or book has",
                            lock.quest
                        ),
                    });
                }
            }
        }
        // A portal row of a map of this campaign that no portal object uses: the editor wrote the
        // row (Add a map) but the map has no portal standing there.
        let platforms: BTreeSet<u32> = self.nodes.iter().map(|n| n.platform).collect();
        let used: BTreeSet<u16> = self.links.iter().map(|l| l.portal_id).collect();
        for (id, row) in &data.portals {
            if platforms.contains(&row.platform)
                && !used.contains(id)
                && self.nodes.iter().any(|n| n.platform != row.platform)
                && data.mod_overlay_portal(*id)
            {
                out.push(Problem {
                    platform: Some(row.platform),
                    error: true,
                    text: format!(
                        "portal row {id} leads to {} but no map has a portal with that id: place a portal and link it",
                        self.node(row.platform)
                            .map_or_else(|| row.platform.to_string(), |n| n.title.clone())
                    ),
                });
            }
        }
        out
    }
}

/// The nearest gate object within [`GATE_REACH`] of a cell.
fn nearest_gate(objects: &[MapObjectFact], cell: (u16, u16)) -> Option<MapObjectFact> {
    objects
        .iter()
        .filter(|o| gate_of(o.object).is_some())
        .map(|o| (chebyshev(o.cell, cell), o))
        .filter(|(d, _)| *d <= GATE_REACH)
        .min_by_key(|(d, o)| (*d, o.cell))
        .map(|(_, o)| *o)
}

fn chebyshev(a: (u16, u16), b: (u16, u16)) -> u16 {
    a.0.abs_diff(b.0).max(a.1.abs_diff(b.1))
}

/// The gate script the mod or the game has for a script id, as text.
fn read_gate_script(data: &CampaignData, platform: u32, script: u16) -> Option<String> {
    if script == 0 {
        return None;
    }
    let name = format!("n{script}.lua");
    let own = data.mod_script_dir(platform).map(|d| d.join(&name));
    if let Some(bytes) = own.and_then(|p| crate::staged::read(&p)) {
        return Some(String::from_utf8_lossy(&bytes).into_owned());
    }
    std::fs::read_dir(data.script_dir(platform))
        .ok()?
        .flatten()
        .map(|e| e.path())
        .find(|p| {
            p.file_name()
                .is_some_and(|n| n.to_string_lossy().eq_ignore_ascii_case(&name))
        })
        .and_then(|p| crate::staged::read(&p))
        .map(|bytes| String::from_utf8_lossy(&bytes).into_owned())
}

/// The lock a gate script the editor wrote carries.
pub fn read_lock(script: &str) -> Option<Lock> {
    let line = script.lines().find_map(|l| l.strip_prefix(LOCK_PREFIX))?;
    serde_json::from_str(line.trim()).ok()
}

/// The gate's script: `OnPortalEvent` with the lock's conditions, in the shipped gates' shape
/// (`script/p1/n3132.lua`).
pub fn gate_script(kind: GateType, lock: &Lock) -> String {
    let json = serde_json::to_string(lock).unwrap_or_else(|_| "{}".to_string());
    let mut s = format!("{LOCK_PREFIX}{json}\r\n");
    s.push_str("-- Made by the Campaign tab's map progression: the gate before the portal.\r\n");
    s.push_str("function CreateStateMachine(_Type,_PlatformId,_NpcId,_X,_Y)\r\n\r\n");
    s.push_str("BeginDefinition(_Type,_PlatformId,_NpcId,_X,_Y)\r\n\r\n");
    s.push_str("OnPortalEvent\r\n{\r\n");
    s.push_str(&format!("\tType = {},\r\n", kind.lua));
    s.push_str("\tOpenConditions = {\r\n");
    for c in lock.conditions() {
        s.push_str(&format!("\t\t{c},\r\n"));
    }
    s.push_str("\t},\r\n\tCloseConditions = {},\r\n\tStayOpen = TRUE,\r\n}\r\n\r\n");
    s.push_str("EndDefinition()\r\n\r\nend\r\n");
    s
}

/// What a lock write did.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct LockWrite {
    pub map: Option<PathBuf>,
    pub script: PathBuf,
    pub gate: (u16, u16),
    pub script_id: u16,
    /// A gate was placed (the map had none near the portal): it must stand where the only way
    /// to the portal passes through it.
    pub placed: bool,
}

/// Lock (or open) the portal on `cell` of `platform`: take the gate beside it, or place a
/// `PortalKeep` gate two cells west and one south of it (where Liannon's keep stands beside its
/// portal), give it a script id, and write its script. The map is written into the mod (copied
/// from the game first when the mod has no copy).
pub fn write_lock(
    data: &CampaignData,
    platform: u32,
    cell: (u16, u16),
    lock: &Lock,
) -> Result<LockWrite, String> {
    let Some(mod_dir) = data.mod_dir.clone() else {
        return Err("the project has no mod folder to write the lock into".to_string());
    };
    let row = data
        .platforms
        .get(&platform)
        .ok_or_else(|| format!("platform {platform} is no map"))?;
    let source = data
        .map_path(platform)
        .ok_or_else(|| format!("platform {platform} has no map file"))?;
    let mut bytes = crate::staged::read(&source)
        .ok_or_else(|| format!("{}: cannot be read", source.display()))?;
    if !link::portals_of(&bytes)?.iter().any(|(c, _)| *c == cell) {
        return Err(format!("no portal stands on {},{}", cell.0, cell.1));
    }
    let objects = link::objects_of(&bytes)?;
    let mut map_changed = false;
    let mut placed = false;
    let (gate_cell, object, mut script) = match nearest_gate(&objects, cell) {
        Some(o) => (o.cell, o.object, o.script),
        None => {
            let at = (cell.0.saturating_sub(2), cell.1.saturating_add(1));
            let keep = GATES[1].closed;
            bytes = link::add_object(&bytes, at, keep, 0)?;
            map_changed = true;
            placed = true;
            (at, keep, 0)
        }
    };
    if script == 0 {
        script = free_script_id(&bytes)?;
        bytes = link::set_object_script(&bytes, gate_cell, object, script)?;
        map_changed = true;
    }
    let kind = gate_of(object).unwrap_or(GATES[1]);
    let text = gate_script(kind, lock);
    let name = format!("n{script}.lua");
    sf_lua::check(&name, text.as_bytes())
        .map_err(|e| format!("{name}: the gate script does not parse: {e}"))?;
    let script_path = mod_dir
        .join("script")
        .join(format!("p{platform}"))
        .join(&name);
    if let Some(parent) = script_path.parent() {
        std::fs::create_dir_all(parent).map_err(|e| format!("{}: {e}", parent.display()))?;
    }
    crate::script::buffer::write_atomic(&script_path, text.as_bytes())
        .map_err(|e| format!("{}: {e}", script_path.display()))?;
    let map = if map_changed {
        let target = crate::platform::map_path_under(&mod_dir, &row.file);
        if let Some(parent) = target.parent() {
            std::fs::create_dir_all(parent).map_err(|e| format!("{}: {e}", parent.display()))?;
        }
        crate::staged::write(&target, &bytes)?;
        Some(target)
    } else {
        None
    };
    Ok(LockWrite {
        map,
        script: script_path,
        gate: gate_cell,
        script_id: script,
        placed,
    })
}

/// A script id no unit and no object of the map uses, from [`FIRST_SCRIPT_ID`] up.
fn free_script_id(map: &[u8]) -> Result<u16, String> {
    let mut used: BTreeSet<u16> = link::npcs_of(map)?.into_iter().map(|n| n.2).collect();
    used.extend(link::objects_of(map)?.into_iter().map(|o| o.script));
    (FIRST_SCRIPT_ID..u16::MAX)
        .find(|id| !used.contains(id))
        .ok_or_else(|| "no free script id".to_string())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::campaign::chain::{ChainMap, ChainPortal};

    fn chain() -> Chain {
        let map = |platform: u32, portals: Vec<(u16, Option<u32>)>| ChainMap {
            platform,
            title: format!("map {platform}"),
            file: format!("C\\m{platform}"),
            portals: Some(
                portals
                    .into_iter()
                    .map(|(id, to)| ChainPortal {
                        portal_id: id,
                        cell: (id, id),
                        angle: 0,
                        to_platform: to,
                        arrival: None,
                        to_title: None,
                    })
                    .collect(),
            ),
            missing_file: false,
        };
        Chain {
            campaign: "C".to_string(),
            maps: vec![
                map(1, vec![(10, Some(2)), (11, None)]),
                map(2, vec![(12, Some(1))]),
                map(3, vec![]),
            ],
            tutorial: None,
            notes: Vec::new(),
        }
    }

    #[test]
    fn unreachable_maps_and_portals_to_nowhere_are_named() {
        let mut data = CampaignData::default();
        for p in [1, 2, 3] {
            data.platforms.insert(
                p,
                crate::campaign::data::PlatformRow {
                    file: format!("C\\m{p}"),
                    kind: 1,
                    string_id: 0,
                    order: p as usize,
                },
            );
        }
        let progression = Progression::build(&data, &chain());
        assert_eq!(progression.start, Some(1));
        assert_eq!(progression.reachable(), [1, 2].into_iter().collect());
        assert_eq!(progression.columns(), vec![vec![1], vec![2], vec![3]]);
        let problems = progression.check(&data, &BTreeSet::new());
        let errors: Vec<&str> = problems
            .iter()
            .filter(|p| p.error)
            .map(|p| p.text.as_str())
            .collect();
        assert_eq!(errors.len(), 2, "{errors:?}");
        assert!(errors
            .iter()
            .any(|e| e.contains("map 3") && e.contains("never reach")));
        assert!(errors
            .iter()
            .any(|e| e.contains("id 11") && e.contains("nowhere")));
    }

    #[test]
    fn a_gate_script_opens_on_the_quest_and_the_level_and_reads_back() {
        let lock = Lock {
            quest: 9000,
            level: 4,
        };
        let text = gate_script(GATES[1], &lock);
        sf_lua::check("n62000.lua", text.as_bytes()).expect("parses");
        assert!(text.contains("Type = PortalKeep"));
        assert!(
            text.contains("QuestState{QuestId = 9000, State = StateSolved, UpdateInterval = 10}")
        );
        assert!(text.contains("AvatarLevel{Level = 4, UpdateInterval = 10}"));
        assert_eq!(read_lock(&text), Some(lock));
        let open = gate_script(GATES[0], &Lock::default());
        assert!(open.contains("OpenConditions = {\r\n\t},"));
        assert_eq!(gate_of(2013).map(|g| g.lua), Some("PortalKeep"));
        assert_eq!(gate_named("StadtTor").map(|g| g.closed), Some(2114));
    }

    /// A 16-cell grid with a wall at x = 8 (the gate at (8,8) is part of it): the walk from the
    /// west to a portal in the east finds the gap at (8,6) beside the gate and names it; closing
    /// the gap closes the way.
    #[test]
    fn a_wall_with_a_gap_leaks_and_a_closed_wall_does_not() {
        use sf_game::map::cell_flags;
        use sf_game::{Cell, MapGrid};
        let wall = |gap: Option<u16>| {
            let mut grid = MapGrid::flat(16);
            for y in 0..16 {
                if Some(y) != gap {
                    let c = Cell::new(8, y);
                    grid.set_dynamic(c, cell_flags::BLOCKED, 0, 0);
                }
            }
            grid.recompute_path_bits();
            grid.label_sectors();
            grid
        };
        let open = wall(Some(6));
        let path = walk_path(&open, &[(2, 8)], (14, 8)).expect("the gap lets the walk through");
        assert!(path.contains(&(8, 6)), "{path:?}");
        assert_eq!(path.first(), Some(&(2, 8)));
        assert!(chebyshev(*path.last().expect("end"), (14, 8)) <= PORTAL_NEAR);
        let leak = leak_cells(&path, (8, 8));
        assert!(leak.contains(&(8, 6)), "{leak:?}");
        assert!(leak.len() <= LEAK_CELLS);
        let closed = wall(None);
        assert!(walk_path(&closed, &[(2, 8)], (14, 8)).is_none());
        // An entry on a blocked cell starts from the nearest open one.
        assert!(walk_path(&open, &[(8, 10)], (14, 8)).is_some());
    }

    #[test]
    fn the_gate_nearest_a_portal_is_its_own() {
        let objects = vec![
            MapObjectFact {
                cell: (66, 203),
                object: 2013,
                script: 3132,
            },
            MapObjectFact {
                cell: (60, 200),
                object: 500,
                script: 0,
            },
            MapObjectFact {
                cell: (90, 90),
                object: 2114,
                script: 0,
            },
        ];
        assert_eq!(
            nearest_gate(&objects, (68, 202)).map(|o| o.script),
            Some(3132)
        );
        assert!(nearest_gate(&objects, (30, 30)).is_none());
    }
}
