// SPDX-License-Identifier: GPL-3.0-or-later
//! The coarse node graph in the world extras image (version 24, PATH-01-14).
//!
//! A graph updated in place is the same graph as a build of the saved cells; it differs in the
//! node numbers, in the order of some neighbour lists, and in its freed nodes. So the image
//! stores only that, relative to the build the load makes from the cells: the freed nodes, each
//! child's number as its difference from the build's (written as the change from the previous
//! difference, which is 0 almost everywhere), and the order of the lists that differ. A
//! fingerprint of the build refuses a load against other cells. A graph the relative form cannot
//! express is written as the whole node table.

use std::collections::BTreeSet;

use sf_game::quad::{FreedNode, QuadNode, QuadTree};

use super::{bad, Reader, Writer, MAX_ITEMS};
use crate::SaveGameError;

/// The form byte: no graph stored, the whole node table, or the differences from a build.
const NONE: u8 = 0;
const TABLE: u8 = 1;
const RELATIVE: u8 = 2;

/// A graph as the image holds it, before the load has the cells to put it together.
pub(super) enum StoredTree {
    Table(Vec<QuadNode>, Vec<FreedNode>),
    /// The relative form's bytes.
    Relative(Vec<u8>),
}

impl StoredTree {
    /// The graph over `built`, the build of the loaded cells. `None` when it does not fit.
    pub(super) fn resolve(&self, built: &QuadTree) -> Option<QuadTree> {
        let side = built.node(0)?.size;
        match self {
            StoredTree::Table(nodes, free) => {
                QuadTree::from_nodes(nodes.clone(), free.clone(), side)
            }
            StoredTree::Relative(bytes) => {
                let mut r = Reader { bytes, at: 0 };
                let tree = relative(&mut r, built).ok()?;
                (r.at == bytes.len()).then_some(tree)
            }
        }
    }
}

/// Write the world's graph, or the "none" byte for `None`.
pub(super) fn put(w: &mut Writer, tree: Option<(&QuadTree, &QuadTree)>) {
    let Some((tree, built)) = tree else {
        w.u8(NONE);
        return;
    };
    if let Some(bytes) = relative_bytes(tree, built) {
        // Only a form that gives the very table back is written.
        let stored = StoredTree::Relative(bytes);
        if stored.resolve(built).as_ref() == Some(tree) {
            if let StoredTree::Relative(bytes) = stored {
                w.u8(RELATIVE);
                w.count(bytes.len());
                w.0.extend_from_slice(&bytes);
                return;
            }
        }
    }
    w.u8(TABLE);
    put_table(w, tree);
}

pub(super) fn get(r: &mut Reader) -> Result<Option<StoredTree>, SaveGameError> {
    match r.u8()? {
        NONE => Ok(None),
        TABLE => {
            let (nodes, free) = get_table(r)?;
            Ok(Some(StoredTree::Table(nodes, free)))
        }
        RELATIVE => {
            let n = r.count()?;
            let end =
                r.at.checked_add(n)
                    .ok_or_else(|| bad("node graph length"))?;
            let bytes = r
                .bytes
                .get(r.at..end)
                .ok_or_else(|| bad("the node graph is cut short"))?
                .to_vec();
            r.at = end;
            Ok(Some(StoredTree::Relative(bytes)))
        }
        _ => Err(bad("an unknown node graph form")),
    }
}

/// FNV-1a over everything of the build the relative form refers to.
fn fingerprint(built: &QuadTree) -> u32 {
    let mut hash = 0x811C_9DC5u32;
    let mut mix = |v: u32| {
        for byte in v.to_le_bytes() {
            hash = (hash ^ u32::from(byte)).wrapping_mul(0x0100_0193);
        }
    };
    for n in built.nodes() {
        mix(u32::from(n.size) | u32::from(n.sector) << 16);
        mix(u32::from(n.x) | u32::from(n.y) << 16);
        n.children.iter().for_each(|&c| mix(c));
        mix(u32::try_from(n.adjacent.len()).unwrap_or(u32::MAX));
        n.adjacent.iter().for_each(|&a| mix(a));
    }
    hash
}

fn put_free(w: &mut Writer, free: &[FreedNode]) {
    w.count(free.len());
    for f in free {
        w.u32(f.node);
        w.u32(f.after);
    }
}

fn get_free(r: &mut Reader) -> Result<Vec<FreedNode>, SaveGameError> {
    let mut free = Vec::new();
    for _ in 0..r.count()? {
        free.push(FreedNode {
            node: r.u32()?,
            after: r.u32()?,
        });
    }
    Ok(free)
}

/// A signed number, zig-zag folded, seven bits a byte.
fn put_signed(w: &mut Writer, v: i64) {
    let mut v = ((v << 1) ^ (v >> 63)) as u64;
    loop {
        let low = (v & 0x7F) as u8;
        v >>= 7;
        if v == 0 {
            w.u8(low);
            return;
        }
        w.u8(low | 0x80);
    }
}

fn get_signed(r: &mut Reader) -> Result<i64, SaveGameError> {
    let mut v = 0u64;
    for shift in (0..35).step_by(7) {
        let byte = r.u8()?;
        v |= u64::from(byte & 0x7F) << shift;
        if byte & 0x80 == 0 {
            return Ok((v >> 1) as i64 ^ -((v & 1) as i64));
        }
    }
    Err(bad("a node graph number runs on"))
}

/// The differences of `tree` from `built`, `None` when they are not the same graph.
fn relative_bytes(tree: &QuadTree, built: &QuadTree) -> Option<Vec<u8>> {
    let mut w = Writer::default();
    w.u32(fingerprint(built));
    put_free(&mut w, tree.free_nodes());
    // `ours[b]` is the number our table gives the build's node `b`. A parent comes before its
    // children in a build's table.
    let mut ours = vec![0u32; built.nodes().len()];
    let mut previous = 0i64;
    for (b, node) in built.nodes().iter().enumerate() {
        let mine = tree.node(*ours.get(b)?)?;
        if mine.is_leaf() != node.is_leaf() {
            return None;
        }
        if node.is_leaf() {
            continue;
        }
        for (&theirs, &child) in node.children.iter().zip(&mine.children) {
            *ours.get_mut(usize::try_from(theirs).ok()?)? = child;
            let difference = i64::from(child) - i64::from(theirs);
            put_signed(&mut w, difference - previous);
            previous = difference;
        }
    }
    // The lists, once every number is known: 0 for the build's order, else 1 and each entry's
    // place in the build's list.
    for (b, node) in built.nodes().iter().enumerate() {
        if !node.is_leaf() {
            continue;
        }
        let mine = tree.node(*ours.get(b)?)?;
        let mapped: Vec<u32> = node
            .adjacent
            .iter()
            .map(|&a| ours.get(usize::try_from(a).ok()?).copied())
            .collect::<Option<_>>()?;
        if mine.adjacent.iter().eq(mapped.iter()) {
            w.u8(0);
            continue;
        }
        if mine.adjacent.len() != mapped.len() {
            return None;
        }
        w.u8(1);
        for a in &mine.adjacent {
            let place = mapped.iter().position(|m| m == a)?;
            w.u8(u8::try_from(place).ok()?);
        }
    }
    Some(w.0)
}

/// Read the relative form over `built`.
fn relative(r: &mut Reader, built: &QuadTree) -> Result<QuadTree, SaveGameError> {
    let unfit = || bad("the node graph does not fit the map");
    if r.u32()? != fingerprint(built) {
        return Err(unfit());
    }
    let free = get_free(r)?;
    // Every number is a node of the build or a freed one.
    let count = built.nodes().len().saturating_add(free.len());
    if count > MAX_ITEMS {
        return Err(unfit());
    }
    let mut ours = vec![0u32; built.nodes().len()];
    let mut taken = BTreeSet::from([0u32]);
    let mut previous = 0i64;
    for node in built.nodes().iter().filter(|n| !n.is_leaf()) {
        for &theirs in &node.children {
            previous = previous.checked_add(get_signed(r)?).ok_or_else(unfit)?;
            let number = i64::from(theirs)
                .checked_add(previous)
                .and_then(|v| u32::try_from(v).ok())
                .filter(|&v| usize::try_from(v).is_ok_and(|v| v < count))
                .ok_or_else(unfit)?;
            if !taken.insert(number) {
                return Err(unfit());
            }
            let slot = usize::try_from(theirs).ok().and_then(|t| ours.get_mut(t));
            *slot.ok_or_else(unfit)? = number;
        }
    }
    let number = |b: u32| -> Result<u32, SaveGameError> {
        usize::try_from(b)
            .ok()
            .and_then(|b| ours.get(b))
            .copied()
            .ok_or_else(unfit)
    };
    let mut nodes = vec![QuadNode::default(); count];
    for (b, node) in built.nodes().iter().enumerate() {
        let mut mine = QuadNode {
            parent: number(node.parent)?,
            size: node.size,
            x: node.x,
            y: node.y,
            sector: node.sector,
            ..QuadNode::default()
        };
        if node.is_leaf() {
            let mapped = node
                .adjacent
                .iter()
                .map(|&a| number(a))
                .collect::<Result<Vec<u32>, _>>()?;
            if r.u8()? == 0 {
                mapped.iter().for_each(|&a| mine.adjacent.push(a));
            } else {
                let mut seen = BTreeSet::new();
                for _ in 0..mapped.len() {
                    let place = usize::from(r.u8()?);
                    if !seen.insert(place) {
                        return Err(unfit());
                    }
                    mine.adjacent
                        .push(mapped.get(place).copied().ok_or_else(unfit)?);
                }
            }
        } else {
            for (slot, &child) in mine.children.iter_mut().zip(&node.children) {
                *slot = number(child)?;
            }
        }
        let at = usize::try_from(number(u32::try_from(b).map_err(|_| unfit())?)?)
            .map_err(|_| unfit())?;
        *nodes.get_mut(at).ok_or_else(unfit)? = mine;
    }
    let side = built.node(0).map_or(0, |n| n.size);
    QuadTree::from_nodes(nodes, free, side).ok_or_else(unfit)
}

/// The whole node table, in the field order of the engine's chunk `0x34` (PATH-01-T3), after
/// the freed nodes as there.
fn put_table(w: &mut Writer, tree: &QuadTree) {
    put_free(w, tree.free_nodes());
    w.count(tree.nodes().len());
    for n in tree.nodes() {
        w.u32(n.parent);
        w.u16(n.size);
        w.u16(n.x);
        w.u16(n.y);
        w.u16(n.sector);
        for child in n.children {
            w.u32(child);
        }
        w.count(n.adjacent.len());
        for a in &n.adjacent {
            w.u32(*a);
        }
    }
}

pub(super) fn get_table(r: &mut Reader) -> Result<(Vec<QuadNode>, Vec<FreedNode>), SaveGameError> {
    let free = get_free(r)?;
    let count = r.count()?;
    // No reservation from the count: a cut image fails at its first missing node.
    let mut nodes = Vec::new();
    for _ in 0..count {
        let mut node = QuadNode {
            parent: r.u32()?,
            size: r.u16()?,
            x: r.u16()?,
            y: r.u16()?,
            sector: r.u16()?,
            ..Default::default()
        };
        for child in &mut node.children {
            *child = r.u32()?;
        }
        for _ in 0..r.count()? {
            node.adjacent.push(r.u32()?);
        }
        nodes.push(node);
    }
    Ok((nodes, free))
}
