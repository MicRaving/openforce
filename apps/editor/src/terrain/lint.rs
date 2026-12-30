// SPDX-License-Identifier: GPL-3.0-or-later
//! Map lint: the checks a map author wants before saving.
//!
//! # What is checked
//!
//! * **Unreachable ground** — passable cells that no start point can walk to. The walk is the
//!   engine's: a step between two neighbouring cells (8 directions, MAP-01-08) is open when both
//!   cells are passable; there is **no corner-cutting rule**. Each unreachable region is one
//!   issue, at its first cell in raster order, with its size.
//! * **Start points** — chunk `0x37` start points (`u16 x, u16 y, u32 word`, CAMPAIGN-01-04); a
//!   map with none cannot be flooded, and a start point on a blocked cell is an error of its own.
//! * **Placements on blocked cells** — units (chunk `0xC`, leading word pair), buildings (chunk
//!   `0xB`, leading word pair) and portals (chunk `0x23`) whose cell is not passable.
//! * **Heights outside `0..=24766`** — the corpus range the editor clamps its brush to
//!   ([`crate::terrain::HEIGHT_MAX`], provisional).
//!
//! The passability the checks read is [`super::passability::PassabilityGrid`], so the lint and the
//! overlay can never disagree about which cells are blocked.
//!
//! A kind that would flood the report (a map with thousands of out-of-range heights) is capped
//! at [`MAX_PER_KIND`] issues, followed by one summary issue that counts the rest.

// The panel lists the issues itself (each row is clickable); LintReport::lines is the text form
// the tests and a future export read, so it carries the dead-code allowance.

use std::collections::VecDeque;

use sf_map::MapDocument;

use super::passability::PassabilityGrid;
use super::HEIGHT_MAX;

/// The most issues of one kind a report lists before it summarises the rest.
pub const MAX_PER_KIND: usize = 200;

/// The 8 neighbour steps (MAP-01-08), `(dx, dy)`.
const STEPS: [(i32, i32); 8] = [
    (1, 0),
    (1, -1),
    (0, -1),
    (-1, -1),
    (-1, 0),
    (-1, 1),
    (0, 1),
    (1, 1),
];

/// What a lint issue is about.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum LintKind {
    /// The map carries no start point, so reachability cannot be judged.
    NoStartPoint,
    /// A start point stands on a blocked cell.
    StartBlocked,
    /// A region of passable cells no start point reaches.
    UnreachableRegion,
    /// A unit is placed on a blocked cell.
    UnitOnBlocked,
    /// A building is placed on a blocked cell.
    BuildingOnBlocked,
    /// A portal is placed on a blocked cell.
    PortalOnBlocked,
    /// A water body's seed stands where the game drops it on load (border band, the void, or an
    /// object's cell), so the map would lose that body in play (MAP-01-10, `0x00752650`).
    WaterSeedDropped,
    /// A cell's height is outside the editor's range.
    HeightOutOfRange,
    /// More issues of one kind than the report lists (the message carries the count).
    Truncated,
}

/// One lint finding.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct LintIssue {
    /// The cell the issue points at.
    pub cell: (u16, u16),
    pub kind: LintKind,
    pub message: String,
}

/// The findings of one lint run.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct LintReport {
    pub issues: Vec<LintIssue>,
}

impl LintReport {
    /// No issue at all.
    pub fn is_clean(&self) -> bool {
        self.issues.is_empty()
    }

    /// How many issues of `kind` the report lists.
    pub fn count(&self, kind: LintKind) -> usize {
        self.issues.iter().filter(|i| i.kind == kind).count()
    }

    /// The report as text lines (the tests and a future export read this).
    #[cfg_attr(not(test), allow(dead_code))]
    pub fn lines(&self) -> Vec<String> {
        self.issues
            .iter()
            .map(|i| format!("({}, {})  {}", i.cell.0, i.cell.1, i.message))
            .collect()
    }

    fn push(&mut self, kinds: &mut Counts, cell: (u16, u16), kind: LintKind, message: String) {
        let Some(slot) = kinds.slot(kind) else {
            return;
        };
        if slot.listed < MAX_PER_KIND {
            slot.listed += 1;
            self.issues.push(LintIssue {
                cell,
                kind,
                message,
            });
        } else {
            slot.dropped += 1;
            if slot.dropped == 1 {
                slot.first_dropped = cell;
            }
        }
    }
}

/// Per-kind bookkeeping for the cap.
#[derive(Default)]
struct Counts {
    slots: Vec<(LintKind, Slot)>,
}

#[derive(Default, Clone, Copy)]
struct Slot {
    listed: usize,
    dropped: usize,
    first_dropped: (u16, u16),
}

impl Counts {
    fn slot(&mut self, kind: LintKind) -> Option<&mut Slot> {
        if let Some(at) = self.slots.iter().position(|(k, _)| *k == kind) {
            return self.slots.get_mut(at).map(|slot| &mut slot.1);
        }
        self.slots.push((kind, Slot::default()));
        self.slots.last_mut().map(|slot| &mut slot.1)
    }
}

/// The cells a map places, as the lint reads them.
#[derive(Clone, Debug, Default)]
pub struct Placements {
    /// Start points (chunk `0x37`).
    pub starts: Vec<(u16, u16)>,
    /// Units (chunk `0xC`).
    pub units: Vec<(u16, u16)>,
    /// Buildings (chunk `0xB`).
    pub buildings: Vec<(u16, u16)>,
    /// Portals (chunk `0x23`).
    pub portals: Vec<(u16, u16)>,
    /// Water seeds (chunk `0x28`).
    pub water: Vec<(u16, u16)>,
}

impl Placements {
    /// Read the placements from a parsed map.
    pub fn from_document(doc: &MapDocument) -> Placements {
        let v = &doc.views;
        Placements {
            starts: v.start_points.iter().map(|s| (s.w0, s.w1)).collect(),
            units: v.objects.iter().map(|o| (o.w0, o.w1)).collect(),
            buildings: v.creos.iter().map(|c| c.cell()).collect(),
            portals: v.portals.iter().map(|p| (p.cell.x(), p.cell.y())).collect(),
            water: super::water::WaterList::from_document(doc)
                .map(|list| list.sources().iter().map(|s| (s.x, s.y)).collect())
                .unwrap_or_default(),
        }
    }

    /// Whether an object, a building or a portal stands on the cell (its anchor). The engine's
    /// Object flag covers the rest of a footprint, which the document alone does not give.
    pub fn object_on(&self, cell: (u16, u16)) -> bool {
        self.units.contains(&cell) || self.buildings.contains(&cell) || self.portals.contains(&cell)
    }
}

/// Lint a map: its passability, its placements and the editable height field.
pub fn lint_document(doc: &MapDocument, pass: &PassabilityGrid, heights: &[u16]) -> LintReport {
    lint_grid(pass, heights, &Placements::from_document(doc))
}

/// Lint from the parts (the document-free core, used by the tests).
pub fn lint_grid(pass: &PassabilityGrid, heights: &[u16], placements: &Placements) -> LintReport {
    let mut report = LintReport::default();
    let mut counts = Counts::default();
    let side = pass.side();

    // Heights.
    for (i, &h) in heights.iter().enumerate() {
        if h > HEIGHT_MAX && side > 0 {
            let x = (i % usize::from(side)) as u16;
            let y = (i / usize::from(side)) as u16;
            report.push(
                &mut counts,
                (x, y),
                LintKind::HeightOutOfRange,
                format!("height {h} is above the editor maximum {HEIGHT_MAX}"),
            );
        }
    }

    // Placements on blocked cells.
    for (list, kind, what) in [
        (&placements.units, LintKind::UnitOnBlocked, "unit"),
        (
            &placements.buildings,
            LintKind::BuildingOnBlocked,
            "building",
        ),
        (&placements.portals, LintKind::PortalOnBlocked, "portal"),
    ] {
        for &(x, y) in list {
            if !pass.passable(x, y) {
                report.push(
                    &mut counts,
                    (x, y),
                    kind,
                    format!(
                        "a {what} stands on a blocked cell: {}",
                        pass.reason(x, y).label()
                    ),
                );
            }
        }
    }

    // Water: a body whose seed the game's own guard refuses is dropped on load, so the map loses
    // its water silently (MAP-01-10, 0x00752650). The guard also refuses a single invalid cell its
    // flood visits; this checks the seed, which the author can fix.
    for &(x, y) in &placements.water {
        let problem = super::water::seed_problem(
            side,
            x,
            y,
            pass.reason(x, y) == super::passability::Reason::Void,
            // Not `pass.under_water`: the grid's water bit is the seed's own body (chunk 0x28
            // floods it), so a seed under *another* body's water is not judged here - the
            // editor's flood already refuses to claim a covered seed (MAP-01-10).
            false,
            placements.object_on((x, y)),
        );
        if let Some(problem) = problem {
            // The seed's own body is the one that sets the water bit, so only a body that stands
            // in none of the map's water can be judged here; the flood's overlap is the editor's
            // own rule.
            report.push(
                &mut counts,
                (x, y),
                LintKind::WaterSeedDropped,
                format!("the water body seeded at ({x}, {y}): {}", problem.message()),
            );
        }
    }

    // Start points and reachability.
    if placements.starts.is_empty() {
        report.push(
            &mut counts,
            (0, 0),
            LintKind::NoStartPoint,
            "the map has no start point, so reachability was not checked".to_string(),
        );
    } else {
        let mut seen = vec![false; usize::from(side) * usize::from(side)];
        let mut any_open_start = false;
        for &(x, y) in &placements.starts {
            if pass.passable(x, y) {
                any_open_start = true;
                flood(pass, (x, y), &mut seen);
            } else {
                report.push(
                    &mut counts,
                    (x, y),
                    LintKind::StartBlocked,
                    format!(
                        "a start point stands on a blocked cell: {}",
                        pass.reason(x, y).label()
                    ),
                );
            }
        }
        if any_open_start {
            for y in 0..side {
                for x in 0..side {
                    let i = usize::from(y) * usize::from(side) + usize::from(x);
                    if seen.get(i).copied().unwrap_or(true) || !pass.passable(x, y) {
                        continue;
                    }
                    let size = flood(pass, (x, y), &mut seen);
                    report.push(
                        &mut counts,
                        (x, y),
                        LintKind::UnreachableRegion,
                        format!(
                            "{size} passable cell{} no start point can reach",
                            crate::ui::widgets::plural_suffix(size)
                        ),
                    );
                }
            }
        }
    }

    // The summaries for capped kinds.
    for (kind, slot) in counts.slots {
        if slot.dropped > 0 {
            report.issues.push(LintIssue {
                cell: slot.first_dropped,
                kind: LintKind::Truncated,
                message: format!(
                    "{} more {kind:?} issue{} not listed (cap {MAX_PER_KIND})",
                    slot.dropped,
                    crate::ui::widgets::plural_suffix(slot.dropped)
                ),
            });
        }
    }
    report
}

/// Flood the passable cells reachable from `from` (which must itself be passable), marking
/// `seen`; returns how many cells were newly reached.
fn flood(pass: &PassabilityGrid, from: (u16, u16), seen: &mut [bool]) -> usize {
    let side = i32::from(pass.side());
    let index = |x: i32, y: i32| (y * side + x) as usize;
    let mut reached = 0usize;
    let mut queue = VecDeque::new();
    if let Some(slot) = seen.get_mut(index(i32::from(from.0), i32::from(from.1))) {
        if *slot {
            return 0;
        }
        *slot = true;
        reached += 1;
        queue.push_back((i32::from(from.0), i32::from(from.1)));
    }
    while let Some((x, y)) = queue.pop_front() {
        for (dx, dy) in STEPS {
            let (nx, ny) = (x + dx, y + dy);
            if nx < 0 || ny < 0 || nx >= side || ny >= side {
                continue;
            }
            if !pass.passable(nx as u16, ny as u16) {
                continue;
            }
            if let Some(slot) = seen.get_mut(index(nx, ny)) {
                if !*slot {
                    *slot = true;
                    reached += 1;
                    queue.push_back((nx, ny));
                }
            }
        }
    }
    reached
}

/// The lint as Problems-dock rows (UX-04). This is an adapter only: the rules above stay the one
/// definition of what a map's lint is.
///
/// The severities are the package check's (`package::validate::lint_map`): a start point on a
/// blocked cell is an **error** (the game cannot flood the map), everything else a warning, and a
/// truncated list a note. Unreachable ground is one row for the whole map - a shipped map carries
/// hundreds of small islands, and the Map tab's own lint panel is where each is listed.
pub fn problems(report: &LintReport) -> Vec<crate::ui::problems::Problem> {
    use crate::ui::problems::{Jump, Problem, Severity};

    let mut rows = Vec::new();
    let mut islands = 0usize;
    let mut first_island = None;
    let mut more_islands = 0usize;
    for issue in &report.issues {
        match issue.kind {
            LintKind::UnreachableRegion => {
                islands += 1;
                first_island.get_or_insert(issue.cell);
            }
            // The cap's summary for the islands is folded into the one island row below; the
            // other kinds keep their own note, which names the cells it stopped listing at.
            LintKind::Truncated if issue.message.contains("UnreachableRegion") => {
                more_islands += issue
                    .message
                    .split_whitespace()
                    .next()
                    .and_then(|n| n.parse::<usize>().ok())
                    .unwrap_or(0);
            }
            LintKind::Truncated => rows.push(
                Problem::new(
                    Severity::Info,
                    crate::ui::problems::Source::Map,
                    "Maps",
                    &issue.message,
                )
                .going_to(Jump::Cell {
                    x: issue.cell.0,
                    y: issue.cell.1,
                }),
            ),
            _ => {
                let severity = match issue.kind {
                    LintKind::StartBlocked => Severity::Error,
                    _ => Severity::Warning,
                };
                rows.push(
                    Problem::new(
                        severity,
                        crate::ui::problems::Source::Map,
                        "Maps",
                        format!("({}, {}) {}", issue.cell.0, issue.cell.1, issue.message),
                    )
                    .going_to(Jump::Cell {
                        x: issue.cell.0,
                        y: issue.cell.1,
                    }),
                );
            }
        }
    }
    if let Some((x, y)) = first_island {
        rows.push(
            Problem::new(
                Severity::Warning,
                crate::ui::problems::Source::Map,
                "Maps",
                format!("{} region{} of passable ground no start point reaches (the first at ({x}, {y}))", 
                    islands + more_islands
                , crate::ui::widgets::plural_suffix(islands + more_islands)),
            )
            .going_to(Jump::Cell { x, y }),
        );
    }
    rows
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::terrain::passability::Reason;

    /// A 6x6 grid with a wall of blocked cells down column 3.
    fn walled() -> PassabilityGrid {
        let mut reasons = vec![Reason::Open; 36];
        for y in 0..6 {
            reasons[y * 6 + 3] = Reason::MapClosed;
        }
        PassabilityGrid::from_reasons(6, reasons)
    }

    #[test]
    fn the_far_side_of_a_wall_is_one_unreachable_region() {
        let placements = Placements {
            starts: vec![(0, 0)],
            ..Placements::default()
        };
        let report = lint_grid(&walled(), &[100; 36], &placements);
        assert_eq!(report.count(LintKind::UnreachableRegion), 1);
        let issue = &report.issues[0];
        assert_eq!(
            issue.cell,
            (4, 0),
            "first cell of the region in raster order"
        );
        assert!(issue.message.starts_with("12 passable"));
    }

    #[test]
    fn a_gap_in_the_wall_joins_the_regions() {
        let mut reasons = vec![Reason::Open; 36];
        for y in 0..6 {
            if y != 2 {
                reasons[y * 6 + 3] = Reason::MapClosed;
            }
        }
        let grid = PassabilityGrid::from_reasons(6, reasons);
        let placements = Placements {
            starts: vec![(0, 0)],
            ..Placements::default()
        };
        assert!(lint_grid(&grid, &[0; 36], &placements).is_clean());
    }

    #[test]
    fn a_diagonal_step_between_blocked_corners_is_open() {
        // MAP-01-08: no corner-cutting rule. Open cells (0,0) and (1,1), blocked (1,0), (0,1).
        let grid = PassabilityGrid::from_reasons(
            2,
            vec![Reason::Open, Reason::Void, Reason::Void, Reason::Open],
        );
        let placements = Placements {
            starts: vec![(0, 0)],
            ..Placements::default()
        };
        assert_eq!(
            lint_grid(&grid, &[0; 4], &placements).count(LintKind::UnreachableRegion),
            0
        );
    }

    #[test]
    fn placements_on_blocked_cells_and_blocked_starts_are_reported() {
        let placements = Placements {
            starts: vec![(3, 3), (0, 0)],
            units: vec![(3, 1), (1, 1)],
            buildings: vec![(3, 2)],
            portals: vec![(3, 4)],
            ..Placements::default()
        };
        let report = lint_grid(&walled(), &[0; 36], &placements);
        assert_eq!(report.count(LintKind::StartBlocked), 1);
        assert_eq!(report.count(LintKind::UnitOnBlocked), 1);
        assert_eq!(report.count(LintKind::BuildingOnBlocked), 1);
        assert_eq!(report.count(LintKind::PortalOnBlocked), 1);
        assert!(!report.lines().is_empty());
    }

    #[test]
    fn no_start_point_is_reported_not_flooded() {
        let report = lint_grid(&walled(), &[0; 36], &Placements::default());
        assert_eq!(report.count(LintKind::NoStartPoint), 1);
        assert_eq!(report.count(LintKind::UnreachableRegion), 0);
    }

    #[test]
    fn heights_past_the_range_are_reported_and_capped() {
        let mut heights = vec![0u16; 36];
        heights[7] = HEIGHT_MAX + 1;
        let one = lint_grid(&PassabilityGrid::open(6), &heights, &Placements::default());
        let issue = one
            .issues
            .iter()
            .find(|i| i.kind == LintKind::HeightOutOfRange)
            .expect("the height is reported");
        assert_eq!(issue.cell, (1, 1));

        // 300 bad cells: 200 listed plus one summary.
        let big = PassabilityGrid::open(20);
        let report = lint_grid(&big, &vec![u16::MAX; 400], &Placements::default());
        assert_eq!(report.count(LintKind::HeightOutOfRange), MAX_PER_KIND);
        assert_eq!(report.count(LintKind::Truncated), 1);
    }

    #[test]
    fn a_water_seed_the_game_would_drop_is_reported() {
        // A 40-cell map: cell (2, 2) is in the border band, (3, 3) is void, (10, 10) is open,
        // (12, 12) has a unit anchored on it.
        let mut reasons = vec![Reason::Open; 40 * 40];
        reasons[3 * 40 + 3] = Reason::Void;
        let pass = PassabilityGrid::from_reasons(40, reasons);
        let placements = Placements {
            units: vec![(12, 12)],
            water: vec![(2, 2), (3, 3), (10, 10), (12, 12)],
            ..Placements::default()
        };
        let report = lint_grid(&pass, &[0u16; 1600], &placements);
        assert_eq!(
            report.count(LintKind::WaterSeedDropped),
            3,
            "{:?}",
            report.lines()
        );
        let lines = report.lines().join("\n");
        assert!(
            lines.contains("(2, 2)"),
            "the seed in the border band: {lines}"
        );
        assert!(lines.contains("(3, 3)"), "the seed on the void: {lines}");
        assert!(lines.contains("(12, 12)"), "the seed on a unit: {lines}");
        assert!(
            !lines.contains("(10, 10)"),
            "an open seed in the map's water margin lints clean: {lines}"
        );
    }

    #[test]
    fn greyfell_lints_without_start_or_height_errors() {
        let Some(root) = std::env::var_os("SPELLFORCE_CORPUS") else {
            eprintln!("skipped: SPELLFORCE_CORPUS absent");
            return;
        };
        let path = std::path::PathBuf::from(root).join("map/campaign/000_Greyfell.map");
        if !path.is_file() {
            eprintln!("skipped: Greyfell absent");
            return;
        }
        let doc = MapDocument::load(&path).expect("Greyfell parses");
        let pass = PassabilityGrid::analyse(&doc, None).expect("Greyfell analyses");
        let heights = doc.height_field().expect("heights");
        let report = lint_document(&doc, &pass, &heights);
        assert_eq!(
            report.count(LintKind::NoStartPoint),
            0,
            "{:?}",
            report.lines()
        );
        assert_eq!(report.count(LintKind::HeightOutOfRange), 0);
        eprintln!(
            "Greyfell lint: {} issue{}",
            report.issues.len(),
            crate::ui::widgets::plural_suffix(report.issues.len())
        );
    }

    #[test]
    fn the_problems_adapter_reports_each_kind_with_its_place_and_severity() {
        use crate::ui::problems::{Jump, Severity};
        let placements = Placements {
            starts: vec![(3, 3), (0, 0)],
            units: vec![(3, 1)],
            ..Placements::default()
        };
        let report = lint_grid(&walled(), &[0; 36], &placements);
        let rows = problems(&report);
        // The blocked start and the unit are one row each; the far side is one island row.
        let blocked = rows
            .iter()
            .find(|row| row.message.contains("a start point stands"))
            .expect("the blocked start is reported");
        assert_eq!(blocked.severity, Severity::Error);
        assert_eq!(blocked.jump, Some(Jump::Cell { x: 3, y: 3 }));
        assert_eq!(blocked.source, crate::ui::problems::Source::Map);
        let unit = rows
            .iter()
            .find(|row| row.message.contains("a unit stands"))
            .expect("the unit is reported");
        assert_eq!(unit.severity, Severity::Warning);
        assert_eq!(unit.jump, Some(Jump::Cell { x: 3, y: 1 }));
        let islands: Vec<&crate::ui::problems::Problem> = rows
            .iter()
            .filter(|row| row.message.contains("no start point reaches"))
            .collect();
        assert_eq!(islands.len(), 1, "the islands are one row: {rows:?}");
        assert!(
            islands[0].message.starts_with("1 region"),
            "one region, its size in the map's own row: {:?}",
            islands[0].message
        );
        assert_eq!(islands[0].jump, Some(Jump::Cell { x: 4, y: 0 }));
    }

    #[test]
    fn a_clean_lint_is_no_row_and_a_capped_kind_keeps_its_note() {
        let clean = lint_grid(
            &PassabilityGrid::open(6),
            &[0; 36],
            &Placements {
                starts: vec![(0, 0)],
                ..Placements::default()
            },
        );
        assert!(problems(&clean).is_empty());

        // 300 heights past the range: 200 rows and the cap's note, which names where it stopped.
        let big = PassabilityGrid::open(20);
        let report = lint_grid(&big, &vec![u16::MAX; 400], &Placements::default());
        let rows = problems(&report);
        assert_eq!(
            rows.iter()
                .filter(|row| row.message.contains("above the editor maximum"))
                .count(),
            MAX_PER_KIND
        );
        let note = rows
            .iter()
            .find(|row| row.message.contains("not listed"))
            .expect("the cap's note");
        assert_eq!(note.severity, crate::ui::problems::Severity::Info);
        assert!(
            note.jump.is_some(),
            "the note points at the first unlisted cell"
        );
    }
}
