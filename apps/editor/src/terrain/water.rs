// SPDX-License-Identifier: GPL-3.0-or-later
//! The map's water (chunk `0x28`): read, edit, flood, encode.
//!
//! # The rule (MAP-01-10, `docs/spec/MAP-01.md`)
//!
//! The chunk is `{u8 count}` followed by `count × {u16 x, u16 y, u16 depth, u8 kind}` — seven
//! bytes a source (`181/181` maps that carry it close as `1 + 7·count`, FORMATS §6). The engine
//! floods each source over the height field: a body is the basin around its seed whose ground
//! lies below `elevation(seed) + depth`, so the **level of a body is its seed's ground plus its
//! depth** — the depth is the one number that sets how high the water stands. A cell deeper
//! than `WADING_DEPTH` (50 units below the level) is blocked (MAP-01-10, MAP-01-08), so a level
//! edit moves both the drawn surface and the walkable set.
//!
//! The field's `kind` byte's meaning is not decoded (MAP-01-10 names it `param`); the editor
//! keeps it verbatim and does not offer it.
//!
//! # Writing back
//!
//! [`WaterList::encode_payload`] produces the chunk's payload; [`crate::terrain::map::OpenMap`]
//! replaces the `0x28` chunk the list was read from, in the same save as the height, tile and
//! starting-building edits. A map that carries no chunk gets one **added** when the author places
//! a body (round 55, e-mapview; version 1, the layout above), and a body placed or removed keeps
//! the file order of the rest: one placement is one undo entry ([`WaterEdit::Add`]), and the one
//! map save writes it.

use sf_map::MapDocument;

/// The chunk's base id.
pub const CHUNK_ID: u16 = 0x28;
/// The record size: `{u16 x, u16 y, u16 depth, u8 kind}`.
pub const RECORD_SIZE: usize = 7;
/// How many sources the count byte can name.
pub const MAX_SOURCES: usize = u8::MAX as usize;
/// The depth below a body's level at which a cell counts as deep water (MAP-01-10: the engine's
/// deep-water cut, `0x00752ED0`; `docs/spec/MAP-01.md` MAP-01-08/10).
pub const WADING_DEPTH: u32 = 50;
/// Water and shore never reach within this many cells of the edge: the engine's flood only looks
/// at cells in `[5, size - 5]` (`0x00752650`'s first test, MAP-01-10), so a source whose basin
/// would reach further in is dropped on load.
pub const WATER_MARGIN: u16 = 5;

/// Why the game drops a water source at a cell, `None` when a seed may stand there.
///
/// The engine's per-cell test (`0x00752650`, called for every cell its flood visits, the seed
/// first) refuses a cell within [`WATER_MARGIN`] of the edge, a cell in water or a building
/// field (`flags & 0x42`), a shore cell (`0x800`), the void (`type == 0`), and a cell an object
/// stands on. This is the seed's own part of that rule: the editor's field has no water or shore
/// flags of its own before the load, so the rest of a basin is checked by the flood itself
/// (MAP-01-10).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SeedProblem {
    /// The seed lies in the engine's border band, which water never enters.
    Border,
    /// The seed is the void: nothing stands in it, and the guard needs a textured cell.
    Void,
    /// The seed already lies under water, so the flood's first cell fails the guard.
    InWater,
    /// An object or a building stands on the seed cell.
    OnObject,
}

impl SeedProblem {
    /// The sentence a panel or a lint row shows, naming the rule.
    pub fn message(self) -> &'static str {
        match self {
            SeedProblem::Border => {
                "the game floods no cell within 5 of the edge, so it drops this body"
            }
            SeedProblem::Void => "the seed is the void, which the water flood refuses",
            SeedProblem::InWater => {
                "the seed already lies under water, which the water flood refuses"
            }
            SeedProblem::OnObject => {
                "an object or building stands on the seed, so the game drops this body"
            }
        }
    }
}

/// Why the game would drop a water body seeded at a cell: the engine's own seed test
/// (`0x00752650`, MAP-01-10) over what the editor knows. `object` is whether an object or a
/// building stands on the cell (its anchor); a footprint's other cells are not modelled here.
pub fn seed_problem(
    side: u16,
    x: u16,
    y: u16,
    void: bool,
    in_water: bool,
    object: bool,
) -> Option<SeedProblem> {
    let margin = WATER_MARGIN;
    if x < margin
        || y < margin
        || x > side.saturating_sub(margin)
        || y > side.saturating_sub(margin)
    {
        return Some(SeedProblem::Border);
    }
    if void {
        return Some(SeedProblem::Void);
    }
    if in_water {
        return Some(SeedProblem::InWater);
    }
    object.then_some(SeedProblem::OnObject)
}

/// What reading or editing the list can refuse.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum WaterError {
    /// The index is past the end of the list.
    NoSuchSource(usize),
    /// The list already names the last source the count byte can hold.
    Full,
    /// The seed of a source lies outside the map.
    OutsideMap { x: u16, y: u16, side: u16 },
}

impl std::fmt::Display for WaterError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            WaterError::NoSuchSource(i) => write!(f, "there is no water body {i}"),
            WaterError::Full => write!(f, "the map already names {} water bodies", MAX_SOURCES),
            WaterError::OutsideMap { x, y, side } => {
                write!(
                    f,
                    "the water seed ({x}, {y}) is outside the {side}-cell map"
                )
            }
        }
    }
}

impl std::error::Error for WaterError {}

/// One water source: a seed cell and the depth its basin is flooded to above the seed's ground.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct WaterSource {
    /// The seed's column.
    pub x: u16,
    /// The seed's row.
    pub y: u16,
    /// The depth, in the engine's height units (0.01 world units each): the level of the body is
    /// the seed's ground height plus this.
    pub depth: u16,
    /// The chunk's last byte; its meaning is not decoded (MAP-01-10), kept verbatim.
    pub kind: u8,
}

/// A body the flood filled: the level and the cells under it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FloodedBody {
    /// The body's surface height, raw engine units (`elevation(seed) + depth`).
    pub level: u32,
    /// The cells the water stands on.
    pub cells: std::collections::BTreeSet<(u16, u16)>,
}

/// The water list of one map.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct WaterList {
    sources: Vec<WaterSource>,
    /// Bytes after the last whole record, kept so an untouched list encodes to the source.
    tail: Vec<u8>,
}

fn le_u16(p: &[u8], at: usize) -> Option<u16> {
    let b = p.get(at..at + 2)?;
    Some(u16::from_le_bytes([*b.first()?, *b.get(1)?]))
}

impl WaterList {
    /// Read a `0x28` payload. A count past the payload's records stops at the last whole one and
    /// keeps the bytes after it, so a damaged chunk survives a round trip.
    pub fn from_payload(payload: &[u8]) -> WaterList {
        let count = usize::from(payload.first().copied().unwrap_or(0)).min(MAX_SOURCES);
        let mut sources = Vec::with_capacity(count);
        let mut at = 1usize;
        for _ in 0..count {
            if at + RECORD_SIZE > payload.len() {
                break;
            }
            let rec = payload.get(at..at + RECORD_SIZE).unwrap_or(&[]);
            sources.push(WaterSource {
                x: le_u16(rec, 0).unwrap_or(0),
                y: le_u16(rec, 2).unwrap_or(0),
                depth: le_u16(rec, 4).unwrap_or(0),
                kind: rec.get(6).copied().unwrap_or(0),
            });
            at += RECORD_SIZE;
        }
        WaterList {
            sources,
            tail: payload.get(at..).unwrap_or(&[]).to_vec(),
        }
    }

    /// Read the map's list: the first `0x28` chunk. `None` when the map carries none (the engine
    /// then floods nothing).
    pub fn from_document(doc: &MapDocument) -> Option<WaterList> {
        let chunk = doc.chunks_with(CHUNK_ID).into_iter().next()?;
        Some(WaterList::from_payload(&chunk.payload))
    }

    /// The sources, in file order.
    pub fn sources(&self) -> &[WaterSource] {
        &self.sources
    }

    /// How many bodies the list names.
    pub fn len(&self) -> usize {
        self.sources.len()
    }

    /// Whether the list names nothing.
    pub fn is_empty(&self) -> bool {
        self.sources.is_empty()
    }

    /// One source.
    pub fn source(&self, index: usize) -> Option<WaterSource> {
        self.sources.get(index).copied()
    }

    /// Encode the chunk payload: the count byte, the records, then any bytes the source had
    /// after the last record.
    pub fn encode_payload(&self) -> Vec<u8> {
        let count = u8::try_from(self.sources.len()).unwrap_or(u8::MAX);
        let mut out = Vec::with_capacity(1 + self.sources.len() * RECORD_SIZE + self.tail.len());
        out.push(count);
        for s in &self.sources {
            out.extend_from_slice(&s.x.to_le_bytes());
            out.extend_from_slice(&s.y.to_le_bytes());
            out.extend_from_slice(&s.depth.to_le_bytes());
            out.push(s.kind);
        }
        out.extend_from_slice(&self.tail);
        out
    }

    /// Change one body's depth. Returns the depth it had.
    pub fn set_depth(&mut self, index: usize, depth: u16) -> Result<u16, WaterError> {
        let source = self
            .sources
            .get_mut(index)
            .ok_or(WaterError::NoSuchSource(index))?;
        let before = source.depth;
        source.depth = depth;
        Ok(before)
    }

    /// Add a body at a seed cell, with the depth that makes its level stand `depth` above the
    /// seed's ground. Refused outside the map and past the count byte's reach.
    pub fn add(
        &mut self,
        x: u16,
        y: u16,
        depth: u16,
        kind: u8,
        side: u16,
    ) -> Result<usize, WaterError> {
        if x >= side || y >= side {
            return Err(WaterError::OutsideMap { x, y, side });
        }
        if self.sources.len() >= MAX_SOURCES {
            return Err(WaterError::Full);
        }
        self.sources.push(WaterSource { x, y, depth, kind });
        Ok(self.sources.len() - 1)
    }

    /// Put a body back at `index` (the redo of a placement). A body appended last needs no index
    /// beyond the list's length; anything past it grows the list to that index.
    pub fn insert(&mut self, index: usize, source: WaterSource) -> Result<(), WaterError> {
        if index > self.sources.len() {
            return Err(WaterError::NoSuchSource(index));
        }
        if self.sources.len() >= MAX_SOURCES {
            return Err(WaterError::Full);
        }
        self.sources.insert(index, source);
        Ok(())
    }

    /// Take a body out (the undo of a placement), keeping the file order of the rest.
    pub fn remove(&mut self, index: usize) -> Result<WaterSource, WaterError> {
        if index >= self.sources.len() {
            return Err(WaterError::NoSuchSource(index));
        }
        Ok(self.sources.remove(index))
    }
}

/// The ground height of a cell, `None` outside the map.
fn ground(heights: &[u16], side: u16, x: u16, y: u16) -> Option<u16> {
    if x >= side || y >= side {
        return None;
    }
    heights
        .get(usize::from(y) * usize::from(side) + usize::from(x))
        .copied()
}

/// A body's level: its seed's ground plus its depth (MAP-01-10).
pub fn level_of(source: &WaterSource, heights: &[u16], side: u16) -> Option<u32> {
    let ground = ground(heights, side, source.x, source.y)?;
    Some(u32::from(ground) + u32::from(source.depth))
}

/// The depth that makes a body's level stand `level` above its seed's ground, clamped to the
/// field's `u16` (`None` outside the map).
pub fn depth_for_level(level: u32, heights: &[u16], side: u16, x: u16, y: u16) -> Option<u16> {
    let ground = u32::from(ground(heights, side, x, y)?);
    Some(u16::try_from(level.saturating_sub(ground)).unwrap_or(u16::MAX))
}

/// Flood the list's sources over the height field: each body is the 8-connected basin around its
/// seed whose ground lies below its level, and a seed already under an earlier body's water adds
/// nothing. The result is **one entry per source, in file order**, `None` for a seed another body
/// already covers. The rule is the editor's (`crate::terrain::scene` draws it this way); the
/// engine's own fill (`0x00751E10`) also refuses a source that touches an object or a building,
/// which the editor's field does not have.
pub fn flood(list: &WaterList, side: u16, heights: &[u16]) -> Vec<Option<FloodedBody>> {
    let mut out = Vec::with_capacity(list.sources.len());
    let mut claimed = std::collections::BTreeSet::new();
    for source in &list.sources {
        if source.x >= side || source.y >= side || claimed.contains(&(source.x, source.y)) {
            out.push(None);
            continue;
        }
        let Some(level) = level_of(source, heights, side) else {
            out.push(None);
            continue;
        };
        let mut cells = std::collections::BTreeSet::new();
        let mut queue = vec![(source.x, source.y)];
        cells.insert((source.x, source.y));
        while let Some((x, y)) = queue.pop() {
            for dy in -1i32..=1 {
                for dx in -1i32..=1 {
                    if dx == 0 && dy == 0 {
                        continue;
                    }
                    let (nx, ny) = (i32::from(x) + dx, i32::from(y) + dy);
                    if nx < 0 || ny < 0 || nx >= i32::from(side) || ny >= i32::from(side) {
                        continue;
                    }
                    let (nx, ny) = (nx as u16, ny as u16);
                    if u32::from(ground(heights, side, nx, ny).unwrap_or(0)) >= level
                        || !cells.insert((nx, ny))
                    {
                        continue;
                    }
                    queue.push((nx, ny));
                }
            }
        }
        claimed.extend(cells.iter().copied());
        out.push(Some(FloodedBody { level, cells }));
    }
    out
}

/// How many of a body's cells are deep water (below the body's level by more than
/// [`WADING_DEPTH`]), i.e. the cells the engine's walk rule closes.
pub fn deep_cells(body: &FloodedBody, heights: &[u16], side: u16) -> usize {
    body.cells
        .iter()
        .filter(|(x, y)| {
            let ground = u32::from(ground(heights, side, *x, *y).unwrap_or(0));
            body.level.saturating_sub(ground) >= WADING_DEPTH
        })
        .count()
}

/// One water edit, for the undo history: a depth change, or a body that was placed (round 55,
/// e-mapview — the editor can now add a seed, `OpenMap::add_water_body`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum WaterEdit {
    /// A body's depth changed, in file order.
    Depth {
        /// The body's index.
        index: usize,
        /// The depth before the edit.
        before: u16,
        /// The depth the edit wrote.
        after: u16,
    },
    /// A body was placed at `index` with `source` (undo removes it, redo puts it back).
    Add {
        /// The body's index.
        index: usize,
        /// The body as placed.
        source: WaterSource,
    },
    /// A body was deleted from `index` (undo puts it back, redo deletes it again; r70).
    Remove {
        /// The body's index.
        index: usize,
        /// The body as it stood.
        source: WaterSource,
    },
}

/// The water edits' undo and redo stacks (the history's bound, like `terrain::history`).
#[derive(Default)]
pub struct WaterHistory {
    undo: Vec<WaterEdit>,
    redo: Vec<WaterEdit>,
}

impl WaterHistory {
    pub fn new() -> Self {
        Self::default()
    }

    /// Record a finished edit. A new edit clears the redo branch; a depth that did not move is not
    /// recorded.
    pub fn push(&mut self, edit: WaterEdit) {
        if let WaterEdit::Depth { before, after, .. } = edit {
            if before == after {
                return;
            }
        }
        self.redo.clear();
        self.undo.push(edit);
        if self.undo.len() > crate::terrain::history::MAX_ENTRIES {
            self.undo.remove(0);
        }
    }

    pub fn take_undo(&mut self) -> Option<WaterEdit> {
        let edit = self.undo.pop()?;
        self.redo.push(edit);
        Some(edit)
    }

    pub fn take_redo(&mut self) -> Option<WaterEdit> {
        let edit = self.redo.pop()?;
        self.undo.push(edit);
        Some(edit)
    }

    pub fn undo_len(&self) -> usize {
        self.undo.len()
    }

    pub fn redo_len(&self) -> usize {
        self.redo.len()
    }

    pub fn clear(&mut self) {
        self.undo.clear();
        self.redo.clear();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn payload() -> Vec<u8> {
        // Two sources: (228, 169) depth 50 kind 1, (10, 20) depth 0 kind 0.
        let mut p = vec![2u8];
        for (x, y, depth, kind) in [(228u16, 169u16, 50u16, 1u8), (10, 20, 0, 0)] {
            p.extend_from_slice(&x.to_le_bytes());
            p.extend_from_slice(&y.to_le_bytes());
            p.extend_from_slice(&depth.to_le_bytes());
            p.push(kind);
        }
        p
    }

    /// The engine's seed guard (MAP-01-10, 0x00752650): the border band, the void, water and an
    /// object drop the body on load, anything else is allowed.
    #[test]
    fn the_seed_guard_names_the_places_water_never_starts() {
        let side = 256u16;
        assert_eq!(
            seed_problem(side, 4, 100, false, false, false),
            Some(SeedProblem::Border),
            "x = 4 is inside the 5-cell border band"
        );
        assert_eq!(
            seed_problem(side, side - 4, 100, false, false, false),
            Some(SeedProblem::Border),
            "the far edge too"
        );
        assert_eq!(
            seed_problem(side, 5, 5, true, false, false),
            Some(SeedProblem::Void)
        );
        assert_eq!(
            seed_problem(side, 100, 100, false, true, false),
            Some(SeedProblem::InWater)
        );
        assert_eq!(
            seed_problem(side, 100, 100, false, false, true),
            Some(SeedProblem::OnObject)
        );
        assert_eq!(seed_problem(side, 5, 5, false, false, false), None);
        assert_eq!(
            seed_problem(side, side - 5, side - 5, false, false, false),
            None
        );
    }

    /// Replaces `every_refusal_names_its_rule` (edkit26): the messages named the engine address,
    /// which user-facing text must not do. Each refusal still says why, in words of its own.
    #[test]
    fn every_refusal_says_why_without_an_engine_reference() {
        let all = [
            SeedProblem::Border,
            SeedProblem::Void,
            SeedProblem::InWater,
            SeedProblem::OnObject,
        ];
        for (index, problem) in all.iter().enumerate() {
            let message = problem.message();
            assert!(
                !message.contains("0x") && !message.contains("MAP-01"),
                "{message}"
            );
            assert!(
                message.contains("seed") || message.contains("edge"),
                "{message}"
            );
            assert!(all[..index].iter().all(|other| other.message() != message));
        }
    }

    #[test]
    fn a_payload_reads_and_encodes_byte_for_byte() {
        let p = payload();
        let list = WaterList::from_payload(&p);
        assert_eq!(list.len(), 2);
        assert_eq!(
            list.source(0),
            Some(WaterSource {
                x: 228,
                y: 169,
                depth: 50,
                kind: 1
            })
        );
        assert_eq!(list.encode_payload(), p);
    }

    #[test]
    fn a_truncated_count_or_record_is_kept_as_a_tail() {
        let mut p = payload();
        p.push(9);
        p.push(9);
        let list = WaterList::from_payload(&p);
        assert_eq!(list.len(), 2);
        assert_eq!(list.encode_payload(), p);
        // A count past the records stops at the last whole one; the count byte is derived, so the
        // re-encode carries the record count, not the source's wrong one.
        let mut short = vec![5u8];
        short.extend_from_slice(&payload()[1..8]);
        let list = WaterList::from_payload(&short);
        assert_eq!(list.len(), 1);
        let encoded = list.encode_payload();
        assert_eq!(encoded.first().copied(), Some(1));
        assert_eq!(encoded.get(1..), short.get(1..), "the record is kept");
        assert!(WaterList::from_payload(&[]).is_empty());
    }

    #[test]
    fn a_depth_edit_moves_the_level_and_undoes() {
        let mut list = WaterList::from_payload(&payload());
        let heights = vec![1500u16; 64 * 64];
        let source = list.source(1).expect("the second source");
        assert_eq!((source.x, source.y), (10, 20));
        assert_eq!(level_of(&source, &heights, 64), Some(1500));
        let before = list.set_depth(1, 70).expect("edits");
        assert_eq!(before, 0);
        assert_eq!(
            level_of(&list.source(1).expect("still there"), &heights, 64),
            Some(1570)
        );
        assert_eq!(depth_for_level(1570, &heights, 64, 10, 20), Some(70));
        assert_eq!(list.set_depth(9, 1), Err(WaterError::NoSuchSource(9)));
        let mut history = WaterHistory::new();
        history.push(WaterEdit::Depth {
            index: 1,
            before,
            after: 70,
        });
        assert!(matches!(
            history.take_undo(),
            Some(WaterEdit::Depth {
                before: 0,
                after: 70,
                ..
            })
        ));
        assert!(matches!(
            history.take_redo(),
            Some(WaterEdit::Depth {
                before: 0,
                after: 70,
                ..
            })
        ));
    }

    #[test]
    fn a_placed_body_inserts_and_removes_in_file_order() {
        let mut list = WaterList::from_payload(&payload());
        let source = WaterSource {
            x: 3,
            y: 4,
            depth: 40,
            kind: 0,
        };
        list.insert(1, source).expect("inside the list");
        assert_eq!(list.len(), 3);
        assert_eq!(list.source(1), Some(source));
        assert_eq!(
            list.source(2),
            Some(WaterSource {
                x: 10,
                y: 20,
                depth: 0,
                kind: 0
            })
        );
        assert_eq!(list.remove(1), Ok(source));
        assert_eq!(list.len(), 2);
        assert_eq!(list.insert(9, source), Err(WaterError::NoSuchSource(9)));
        assert_eq!(list.remove(9), Err(WaterError::NoSuchSource(9)));
        let mut history = WaterHistory::new();
        history.push(WaterEdit::Add { index: 2, source });
        assert!(matches!(
            history.take_undo(),
            Some(WaterEdit::Add { index: 2, .. })
        ));
        assert_eq!(history.undo_len(), 0);
    }

    #[test]
    fn the_flood_fills_the_basin_below_the_level() {
        // A 8x8 field: a hollow of ground 100 around (3, 3), the rest at 200.
        let side = 8u16;
        let mut heights = vec![200u16; usize::from(side) * usize::from(side)];
        for y in 2..6usize {
            for x in 2..6usize {
                if let Some(slot) = heights.get_mut(y * usize::from(side) + x) {
                    *slot = 100;
                }
            }
        }
        let mut list = WaterList::default();
        list.add(3, 3, 10, 0, side).expect("inside the map");
        assert_eq!(
            list.add(9, 3, 10, 0, side),
            Err(WaterError::OutsideMap { x: 9, y: 3, side })
        );
        let flooded = flood(&list, side, &heights);
        assert_eq!(flooded.len(), 1);
        let body = flooded.first().cloned().flatten().expect("one body");
        assert_eq!(body.level, 110);
        assert_eq!(body.cells.len(), 16, "the 4x4 hollow");
        assert!(body.cells.contains(&(3, 3)));
        assert!(!body.cells.contains(&(1, 3)), "the wall at 200 stays dry");
        // A raised level floods the wall row too.
        list.set_depth(0, 110).expect("edits");
        let flooded = flood(&list, side, &heights);
        assert!(flooded
            .first()
            .and_then(|b| b.as_ref())
            .is_some_and(|b| b.cells.len() > 16));
        assert_eq!(deep_cells(&body, &heights, side), 0, "10 units is wading");
        list.set_depth(0, WADING_DEPTH as u16).expect("edits");
        let flooded = flood(&list, side, &heights);
        let body = flooded.first().cloned().flatten().expect("one body");
        assert_eq!(deep_cells(&body, &heights, side), 16);
        // A second seed inside the first body's water adds nothing and keeps its slot.
        list.add(3, 4, 10, 0, side).expect("inside the map");
        let flooded = flood(&list, side, &heights);
        assert_eq!(flooded.len(), 2);
        assert!(flooded.get(1).cloned().flatten().is_none());
    }

    #[test]
    fn a_corpus_map_reads_and_round_trips_its_water() {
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
        let Some(list) = WaterList::from_document(&doc) else {
            eprintln!("Greyfell carries no chunk 0x28");
            return;
        };
        let chunk = doc
            .chunks_with(CHUNK_ID)
            .into_iter()
            .next()
            .expect("the chunk the list came from");
        assert_eq!(list.encode_payload(), chunk.payload);
        assert_eq!(
            list.len(),
            usize::from(chunk.payload.first().copied().unwrap_or(0))
        );
        eprintln!(
            "Greyfell water: {} source{}, deepest depth {}",
            list.len(),
            crate::ui::widgets::plural_suffix(list.len()),
            list.sources().iter().map(|s| s.depth).max().unwrap_or(0)
        );
    }
}
