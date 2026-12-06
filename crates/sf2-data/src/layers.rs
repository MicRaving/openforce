// SPDX-License-Identifier: GPL-3.0-or-later
//! The database layer stack: every mounted layer's `GameData.cff`, last one wins, origin kept.
//!
//! A product mounts the layers of its own slot table (`sf2_pak::products`, SF2-ADDONS-LAYER-SLOTS:
//! Gold `base, addon1`; Faith in Destiny `base, addon1, addon2, mod, dlc`; Demons of the Past
//! `base, addon1, addon2, addon3, mod, dlc`), each with its own database. The engine runs the same
//! loader list once per layer, and a record's id is its key in a `std::map`, so a later layer's
//! record **overwrites** an earlier one's (`docs/spec/SF2-PRODUCTS.md`, SF2-PRODUCTS-STACK).
//! [`LayerStack`] keeps that rule, and keeps for every record the layers that list it, as the engine
//! does with its layer bit mask on generic items, prefixes and suffixes. The mask is `1 << slot` of
//! the **stack's product**, so the stack records the product that wrote it
//! (SF2-ADDONS-LAYER-ORIGIN).
//!
//! Two things are **not** merged:
//!
//! - `Survival.cff` (Demons of the Past) is a second namespace. Its 84 unit records reuse ids that
//!   exist in the main table; [`LayerStack::survival_get`] reads it apart.
//! - Chunks that carry no id (the race-table-like blobs 9012, 9020, 9026, 9033, chunk 9000) are not
//!   keyed; [`LayerStack::top_chunk`] names the newest layer that carries them.
//!
//! Iteration is in `(chunk, id)` order, so a replay sees the same sequence every run.

use std::collections::BTreeMap;
use std::error::Error;
use std::fmt;

use sf2_pak::{Layer, LayerMask, PakError, Product, ProductMount};

use crate::plan::{Record, Value};
use crate::{Chunk, Database, DbError};

/// How a chunk's records are identified across layers.
///
/// src: SF2-PRODUCTS-STACK. Ids are measured per chunk (`sf2addons\ids.py`): the first number of a
/// record is its id in every unit, item, spell, quest, object, head and text chunk, the building
/// chunks open with the building share whose second field is the id, and the four chunks below
/// carry no id at all.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Keying {
    /// The record's first number is its id.
    First,
    /// A building record (9007, 9008): the `u16` after the share's version byte is the id.
    BuildingId,
    /// No id: the chunk is a table whose newest copy replaces the older ones whole.
    WholeChunk,
}

/// The keying rule of a chunk id.
pub const fn keying(chunk: u16) -> Keying {
    match chunk {
        9007 | 9008 => Keying::BuildingId,
        9012 | 9020 | 9026 | 9033 => Keying::WholeChunk,
        _ => Keying::First,
    }
}

/// The relative path of a layer's language database, beside its `GameData.cff`.
///
/// src: 0x00717820 [decomp] - the layer loop mounts `<slot dir>GameData.cff` and then
/// `<slot dir><language>.cff`, with the language `language.xml` states and the literal `.cff`
/// (0x00b6e0c0); a file that does not open is skipped like a missing database. The mount is per slot,
/// so `language` is the setting's name unchanged, whatever spelling the install's file uses
/// (SF2-TEXT-MOUNT). The path is only a name: `ProductMount::read` resolves loose names inside the
/// install root and archive keys case-insensitively, so a crafted setting cannot leave the root.
pub fn language_path(layer: Layer, language: &str) -> String {
    format!("{}/data/{language}.cff", layer.name())
}

fn first_number(values: &[Value]) -> Option<u32> {
    match values.first()? {
        Value::U8(v) => Some(u32::from(*v)),
        Value::U16(v) => Some(u32::from(*v)),
        Value::U32(v) => Some(*v),
        Value::Group(inner) => first_number(inner),
        Value::List(entries) => first_number(entries.first()?),
        _ => None,
    }
}

/// A record's id under its chunk's [`Keying`]; `None` for a chunk without ids or a record that
/// does not open with one.
pub fn record_key(chunk: u16, record: &Record) -> Option<u32> {
    match keying(chunk) {
        Keying::WholeChunk => None,
        Keying::First => first_number(&record.fields),
        Keying::BuildingId => match record.fields.first()? {
            Value::Group(share) => match share.get(1)? {
                Value::U16(id) => Some(u32::from(*id)),
                _ => None,
            },
            _ => None,
        },
    }
}

/// Whether two records carry the same content (their place in the file does not count).
fn same_content(a: &Record, b: &Record) -> bool {
    a.version == b.version && a.fields == b.fields
}

/// A record of the stack, with where it came from.
#[derive(Debug, Clone, Copy)]
pub struct Resolved<'a> {
    /// The chunk id.
    pub chunk: u16,
    /// The record id.
    pub id: u32,
    /// The winning record: the newest layer's copy.
    pub record: &'a Record,
    /// The layer whose copy won.
    pub origin: Layer,
    /// The layer that listed the id first.
    pub introduced: Layer,
    /// Every layer that lists the id, as the engine's layer mask: bit `1 << slot` of the stack's
    /// product's slot table (SF2-ADDONS-LAYER-ORIGIN).
    pub listed_in: LayerMask,
    /// Whether a later layer re-listed the id with different content.
    pub changed: bool,
}

/// One id a later layer listed again.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Override {
    /// The chunk id.
    pub chunk: u16,
    /// The record id.
    pub id: u32,
    /// The layer whose copy was replaced.
    pub from: Layer,
    /// The layer whose copy replaced it.
    pub to: Layer,
    /// `false` when the later copy is byte-for-byte the same content (a re-listing).
    pub changed: bool,
}

#[derive(Debug, Clone, Copy)]
struct Slot {
    layer: usize,
    record: usize,
    introduced: Layer,
    listed: LayerMask,
    changed: bool,
}

#[derive(Debug)]
struct LayerData {
    layer: Layer,
    database: Database,
}

/// A second database kept in its own namespace.
#[derive(Debug)]
struct Namespace {
    database: Database,
    index: BTreeMap<(u16, u32), (usize, usize)>,
}

impl Namespace {
    fn new(database: Database) -> Self {
        let mut index = BTreeMap::new();
        for (ci, chunk) in database.chunks().iter().enumerate() {
            if let Some(records) = chunk.records() {
                for (ri, record) in records.iter().enumerate() {
                    if let Some(id) = record_key(chunk.id(), record) {
                        index.insert((chunk.id(), id), (ci, ri));
                    }
                }
            }
        }
        Self { database, index }
    }

    fn get(&self, chunk: u16, id: u32) -> Option<&Record> {
        let (ci, ri) = self.index.get(&(chunk, id))?;
        self.database.chunks().get(*ci)?.records()?.get(*ri)
    }
}

/// The id-keyed records of a product's layers, newest layer winning.
#[derive(Debug)]
pub struct LayerStack {
    product: Product,
    layers: Vec<LayerData>,
    index: BTreeMap<(u16, u32), Slot>,
    overrides: Vec<Override>,
    duplicates: Vec<(u16, u32, Layer)>,
    unkeyed: usize,
    survival: Option<Namespace>,
}

impl LayerStack {
    /// Build a stack from already-read databases, oldest layer first. The layers must be in
    /// strictly ascending stack order and every one of them must be in the product's slot table;
    /// the origin masks are `1 << slot` of that table (SF2-ADDONS-LAYER-ORIGIN).
    pub fn from_databases(
        product: Product,
        layers: Vec<(Layer, Database)>,
        survival: Option<Database>,
    ) -> Result<Self, StackError> {
        if layers.windows(2).any(|w| match (w.first(), w.get(1)) {
            (Some(a), Some(b)) => a.0 >= b.0,
            _ => false,
        }) {
            return Err(StackError::Order);
        }
        if let Some((layer, _)) = layers.iter().find(|(layer, _)| !product.has_layer(*layer)) {
            return Err(StackError::NotMounted {
                product,
                layer: *layer,
            });
        }
        let layers: Vec<LayerData> = layers
            .into_iter()
            .map(|(layer, database)| LayerData { layer, database })
            .collect();

        let mut index: BTreeMap<(u16, u32), Slot> = BTreeMap::new();
        let mut overrides = Vec::new();
        let mut duplicates = Vec::new();
        let mut unkeyed = 0;
        for (li, data) in layers.iter().enumerate() {
            for chunk in data.database.chunks() {
                if keying(chunk.id()) == Keying::WholeChunk {
                    continue;
                }
                let Some(records) = chunk.records() else {
                    continue;
                };
                for (ri, record) in records.iter().enumerate() {
                    let Some(id) = record_key(chunk.id(), record) else {
                        unkeyed += 1;
                        continue;
                    };
                    let key = (chunk.id(), id);
                    match index.get_mut(&key) {
                        None => {
                            index.insert(
                                key,
                                Slot {
                                    layer: li,
                                    record: ri,
                                    introduced: data.layer,
                                    listed: LayerMask::of(product, data.layer),
                                    changed: false,
                                },
                            );
                        }
                        Some(slot) => {
                            let old_layer = layers.get(slot.layer);
                            let old = old_layer
                                .and_then(|l| l.database.chunk(chunk.id()))
                                .and_then(Chunk::records)
                                .and_then(|r| r.get(slot.record));
                            let changed = old.is_none_or(|o| !same_content(o, record));
                            if slot.layer == li {
                                duplicates.push((chunk.id(), id, data.layer));
                            } else {
                                overrides.push(Override {
                                    chunk: chunk.id(),
                                    id,
                                    from: old_layer.map_or(data.layer, |l| l.layer),
                                    to: data.layer,
                                    changed,
                                });
                            }
                            slot.layer = li;
                            slot.record = ri;
                            slot.listed = slot.listed.with(data.layer);
                            slot.changed |= changed && slot.layer != usize::MAX;
                        }
                    }
                }
            }
        }
        overrides.sort_by_key(|o| (o.chunk, o.id, o.to));
        Ok(Self {
            product,
            layers,
            index,
            overrides,
            duplicates,
            unkeyed,
            survival: survival.map(Namespace::new),
        })
    }

    /// Read and stack every layer a mounted product carries, plus its `Survival.cff` when it has
    /// one. A layer without a database file is skipped, as the engine skips an empty slot.
    pub fn from_mount(mount: &ProductMount) -> Result<Self, StackError> {
        let mut layers = Vec::new();
        for layer in mount.layers() {
            let Some(bytes) = mount.read_database(*layer) else {
                continue;
            };
            let bytes = bytes.map_err(StackError::Pak)?;
            let database = Database::from_bytes(&bytes).map_err(|source| StackError::Db {
                layer: *layer,
                source,
            })?;
            layers.push((*layer, database));
        }
        let mut survival = None;
        for layer in mount.layers() {
            if let Some(path) = layer.survival_database() {
                if mount.contains(path) {
                    let bytes = mount.read(path).map_err(StackError::Pak)?;
                    survival =
                        Some(
                            Database::from_bytes(&bytes).map_err(|source| StackError::Db {
                                layer: *layer,
                                source,
                            })?,
                        );
                }
            }
        }
        Self::from_databases(mount.product(), layers, survival)
    }

    /// The product whose slot table the stack was built from, and therefore whose slots the origin
    /// masks count (SF2-ADDONS-LAYER-ORIGIN).
    pub fn product(&self) -> Product {
        self.product
    }

    /// The layers in the stack, oldest first.
    pub fn layers(&self) -> impl Iterator<Item = Layer> + '_ {
        self.layers.iter().map(|l| l.layer)
    }

    /// One layer's own database, before stacking.
    pub fn database(&self, layer: Layer) -> Option<&Database> {
        self.layers
            .iter()
            .find(|l| l.layer == layer)
            .map(|l| &l.database)
    }

    fn resolve(&self, key: (u16, u32), slot: &Slot) -> Option<Resolved<'_>> {
        let data = self.layers.get(slot.layer)?;
        let record = data
            .database
            .chunk(key.0)
            .and_then(Chunk::records)
            .and_then(|r| r.get(slot.record))?;
        Some(Resolved {
            chunk: key.0,
            id: key.1,
            record,
            origin: data.layer,
            introduced: slot.introduced,
            listed_in: slot.listed,
            changed: slot.changed,
        })
    }

    /// The record `id` of `chunk`, from the newest layer that lists it.
    pub fn get(&self, chunk: u16, id: u32) -> Option<Resolved<'_>> {
        let slot = self.index.get(&(chunk, id))?;
        self.resolve((chunk, id), slot)
    }

    /// Every keyed record, in `(chunk, id)` order.
    pub fn iter(&self) -> impl Iterator<Item = Resolved<'_>> + '_ {
        self.index.iter().filter_map(|(k, s)| self.resolve(*k, s))
    }

    /// Every record of one chunk, in id order.
    pub fn iter_chunk(&self, chunk: u16) -> impl Iterator<Item = Resolved<'_>> + '_ {
        self.index
            .range((chunk, 0)..=(chunk, u32::MAX))
            .filter_map(|(k, s)| self.resolve(*k, s))
    }

    /// Number of keyed records in the stack.
    pub fn len(&self) -> usize {
        self.index.len()
    }

    /// Whether the stack holds no keyed record.
    pub fn is_empty(&self) -> bool {
        self.index.is_empty()
    }

    /// Number of keyed records of one chunk.
    pub fn chunk_len(&self, chunk: u16) -> usize {
        self.index.range((chunk, 0)..=(chunk, u32::MAX)).count()
    }

    /// The ids a later layer listed again, in `(chunk, id)` order.
    pub fn overrides(&self) -> &[Override] {
        &self.overrides
    }

    /// Re-listings whose content differs from the copy they replace.
    pub fn changed_overrides(&self) -> impl Iterator<Item = &Override> {
        self.overrides.iter().filter(|o| o.changed)
    }

    /// Ids listed twice inside one layer's file (the later one wins). Zero on every shipped file.
    pub fn within_layer_duplicates(&self) -> usize {
        self.duplicates.len()
    }

    /// The (chunk, id, layer) of every id listed twice inside one layer's file.
    pub fn duplicate_keys(&self) -> &[(u16, u32, Layer)] {
        &self.duplicates
    }

    /// Records of a keyed chunk that did not open with an id. Zero on every shipped file.
    pub fn unkeyed_records(&self) -> usize {
        self.unkeyed
    }

    /// The newest layer that carries `chunk` with at least one record or any bytes, and the chunk.
    /// This is the answer for the chunks without ids ([`Keying::WholeChunk`]) and for chunk 9000.
    pub fn top_chunk(&self, chunk: u16) -> Option<(Layer, &Chunk)> {
        self.layers.iter().rev().find_map(|l| {
            l.database
                .chunk(chunk)
                .filter(|c| c.count() > 0)
                .map(|c| (l.layer, c))
        })
    }

    /// The second namespace of `Survival.cff`, when the product carries it.
    pub fn survival(&self) -> Option<&Database> {
        self.survival.as_ref().map(|n| &n.database)
    }

    /// A record of `Survival.cff`. Never falls back to the main stack: the ids are a different
    /// namespace.
    pub fn survival_get(&self, chunk: u16, id: u32) -> Option<&Record> {
        self.survival.as_ref()?.get(chunk, id)
    }
}

/// Why a stack could not be built.
#[derive(Debug)]
pub enum StackError {
    /// The layers were not given in strictly ascending stack order.
    Order,
    /// A layer of the list is not in the product's slot table, so it has no origin bit.
    NotMounted {
        /// The product whose table was asked.
        product: Product,
        /// The layer the stack was given.
        layer: Layer,
    },
    /// An archive or file of the install could not be read.
    Pak(PakError),
    /// A layer's database did not parse.
    Db {
        /// The layer.
        layer: Layer,
        /// What failed.
        source: DbError,
    },
}

impl fmt::Display for StackError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Order => write!(f, "layers are not in ascending stack order"),
            Self::NotMounted { product, layer } => {
                write!(f, "{} is not a layer of {}", layer.name(), product.name())
            }
            Self::Pak(e) => write!(f, "{e}"),
            Self::Db { layer, source } => write!(f, "{}: {source}", layer.database_path()),
        }
    }
}

impl Error for StackError {
    fn source(&self) -> Option<&(dyn Error + 'static)> {
        match self {
            Self::Order | Self::NotMounted { .. } => None,
            Self::Pak(e) => Some(e),
            Self::Db { source, .. } => Some(source),
        }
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

    fn image(chunks: &[(u16, Vec<u8>)]) -> Vec<u8> {
        let mut out = Vec::new();
        out.extend_from_slice(&sf_io::chunkfile::MAGIC.to_le_bytes());
        out.extend_from_slice(&crate::DATABASE_CONTAINER_VERSION.to_le_bytes());
        out.extend_from_slice(&[0u8; 12]);
        for (id, data) in chunks {
            out.extend_from_slice(&u32::from(*id).to_le_bytes());
            out.extend_from_slice(&0u16.to_le_bytes());
            out.extend_from_slice(&(data.len() as u32).to_le_bytes());
            out.extend_from_slice(&1u16.to_le_bytes());
            out.extend_from_slice(&(data.len() as u32).to_le_bytes());
            out.extend_from_slice(data);
        }
        out
    }

    fn payload(records: &[Vec<u8>]) -> Vec<u8> {
        let mut data = (records.len() as u32).to_le_bytes().to_vec();
        for r in records {
            data.extend_from_slice(r);
        }
        data
    }

    fn db(chunk: u16, records: &[Vec<u8>]) -> Database {
        Database::from_bytes(&image(&[(chunk, payload(records))])).unwrap()
    }

    fn text(s: &str) -> Vec<u8> {
        let mut v = (s.len() as u32).to_le_bytes().to_vec();
        v.extend_from_slice(s.as_bytes());
        v
    }

    /// One record of chunk 9038 (`CResAbility`: version 2, `u32` id, `u8`, two strings).
    fn ability(id: u32, name: &str) -> Vec<u8> {
        let mut r = vec![2u8];
        r.extend_from_slice(&id.to_le_bytes());
        r.push(0);
        r.extend(text(name));
        r.extend(text(name));
        r
    }

    fn name_of(r: &Resolved<'_>) -> String {
        match &r.record.fields[2] {
            Value::Str(s) => s.clone(),
            other => panic!("{other:?}"),
        }
    }

    #[test]
    fn the_keying_table_names_the_four_whole_chunks() {
        for id in [9012, 9020, 9026, 9033] {
            assert_eq!(keying(id), Keying::WholeChunk);
        }
        assert_eq!(keying(9001), Keying::First);
        assert_eq!(keying(9008), Keying::BuildingId);
    }

    #[test]
    fn a_later_layer_wins_and_the_origin_is_kept() {
        let base = db(9038, &[ability(1, "a"), ability(2, "b"), ability(3, "c")]);
        let addon1 = db(9038, &[ability(4, "d")]);
        // addon2 changes id 2, re-lists id 3 unchanged, adds id 5.
        let addon2 = db(9038, &[ability(2, "B2"), ability(3, "c"), ability(5, "e")]);
        let stack = LayerStack::from_databases(
            Product::DemonsOfThePast,
            vec![
                (Layer::Base, base),
                (Layer::Addon1, addon1),
                (Layer::Addon2, addon2),
            ],
            None,
        )
        .unwrap();
        assert_eq!(stack.len(), 5);
        assert_eq!(stack.product(), Product::DemonsOfThePast);
        assert_eq!(stack.within_layer_duplicates(), 0);
        let two = stack.get(9038, 2).unwrap();
        assert_eq!(name_of(&two), "B2");
        assert_eq!(two.origin, Layer::Addon2);
        assert_eq!(two.introduced, Layer::Base);
        assert!(two.changed);
        assert_eq!(
            two.listed_in.layers().collect::<Vec<_>>(),
            [Layer::Base, Layer::Addon2]
        );
        let three = stack.get(9038, 3).unwrap();
        assert!(!three.changed, "a re-listing is not a change");
        assert_eq!(three.origin, Layer::Addon2);
        let one = stack.get(9038, 1).unwrap();
        assert_eq!(
            (one.origin, one.introduced, one.changed),
            (Layer::Base, Layer::Base, false)
        );
        assert_eq!(stack.get(9038, 5).unwrap().origin, Layer::Addon2);
        assert!(stack.get(9038, 6).is_none());
        // Two re-listings, one of them a change.
        assert_eq!(stack.overrides().len(), 2);
        assert_eq!(stack.changed_overrides().count(), 1);
        assert_eq!(stack.overrides()[0].from, Layer::Base);
        assert_eq!(stack.overrides()[0].to, Layer::Addon2);
    }

    #[test]
    fn iteration_is_in_id_order_whatever_the_file_order() {
        let base = db(9038, &[ability(9, "i"), ability(3, "c")]);
        let addon = db(9038, &[ability(5, "e"), ability(1, "a")]);
        let stack = LayerStack::from_databases(
            Product::DemonsOfThePast,
            vec![(Layer::Base, base), (Layer::Addon1, addon)],
            None,
        )
        .unwrap();
        let ids: Vec<u32> = stack.iter_chunk(9038).map(|r| r.id).collect();
        assert_eq!(ids, [1, 3, 5, 9]);
        assert_eq!(stack.chunk_len(9038), 4);
        assert_eq!(stack.chunk_len(9001), 0);
    }

    #[test]
    fn an_id_listed_twice_in_one_layer_is_counted_and_the_later_one_wins() {
        let base = db(9038, &[ability(1, "first"), ability(1, "second")]);
        let stack =
            LayerStack::from_databases(Product::DemonsOfThePast, vec![(Layer::Base, base)], None)
                .unwrap();
        assert_eq!(stack.within_layer_duplicates(), 1);
        assert_eq!(name_of(&stack.get(9038, 1).unwrap()), "second");
        assert!(stack.overrides().is_empty());
    }

    #[test]
    fn the_survival_namespace_is_never_merged() {
        let base = db(9038, &[ability(1, "main")]);
        let survival = db(9038, &[ability(1, "survival"), ability(7, "only-survival")]);
        let stack = LayerStack::from_databases(
            Product::DemonsOfThePast,
            vec![(Layer::Base, base)],
            Some(survival),
        )
        .unwrap();
        assert_eq!(stack.len(), 1, "survival ids are not in the main index");
        assert_eq!(name_of(&stack.get(9038, 1).unwrap()), "main");
        assert!(stack.get(9038, 7).is_none());
        let s = stack.survival_get(9038, 1).unwrap();
        assert_eq!(s.fields[2], Value::Str("survival".to_string()));
        assert!(stack.survival_get(9038, 7).is_some());
        assert!(stack.survival_get(9038, 2).is_none());
    }

    #[test]
    fn stacks_must_be_in_stack_order() {
        let a = db(9038, &[]);
        let b = db(9038, &[]);
        assert!(matches!(
            LayerStack::from_databases(
                Product::DemonsOfThePast,
                vec![(Layer::Addon1, a), (Layer::Base, b)],
                None
            ),
            Err(StackError::Order)
        ));
    }

    #[test]
    fn a_layer_outside_the_products_table_is_refused() {
        let a = db(9038, &[]);
        // Gold's table is base + addon1; addon2 has no slot there, so it has no origin bit.
        assert!(matches!(
            LayerStack::from_databases(
                Product::Gold,
                vec![(Layer::Base, a), (Layer::Addon2, db(9038, &[]))],
                None
            ),
            Err(StackError::NotMounted {
                product: Product::Gold,
                layer: Layer::Addon2
            })
        ));
    }

    #[test]
    fn the_listed_mask_counts_the_products_slots() {
        // The same layer sits at slot 3 in one product and at slot 4 in the other, so the mask a
        // record carries is only readable through the stack's product (SF2-ADDONS-LAYER-ORIGIN).
        let fid = LayerStack::from_databases(
            Product::FaithInDestiny,
            vec![
                (Layer::Base, db(9038, &[ability(1, "a")])),
                (Layer::Mod, db(9038, &[ability(2, "m")])),
            ],
            None,
        )
        .unwrap();
        assert_eq!(fid.get(9038, 1).unwrap().listed_in.bits(), 1 << 0);
        let mod_entry = fid.get(9038, 2).unwrap();
        assert_eq!(mod_entry.listed_in.bits(), 1 << 3, "FiD mod is slot 3");
        assert!(mod_entry.listed_in.contains(Layer::Mod));
        assert!(!mod_entry.listed_in.contains(Layer::Addon3));
        assert_eq!(mod_entry.listed_in.product(), Product::FaithInDestiny);

        let dotp = LayerStack::from_databases(
            Product::DemonsOfThePast,
            vec![
                (Layer::Base, db(9038, &[ability(1, "a")])),
                (Layer::Addon3, db(9038, &[ability(2, "m")])),
            ],
            None,
        )
        .unwrap();
        let addon3_entry = dotp.get(9038, 2).unwrap();
        assert_eq!(
            addon3_entry.listed_in.bits(),
            1 << 3,
            "DotP addon3 is slot 3"
        );
        assert!(addon3_entry.listed_in.contains(Layer::Addon3));
        assert!(!addon3_entry.listed_in.contains(Layer::Mod));

        let dotp_mod = LayerStack::from_databases(
            Product::DemonsOfThePast,
            vec![
                (Layer::Base, db(9038, &[ability(1, "a")])),
                (Layer::Mod, db(9038, &[ability(2, "m")])),
            ],
            None,
        )
        .unwrap();
        assert_eq!(
            dotp_mod.get(9038, 2).unwrap().listed_in.bits(),
            1 << 4,
            "DotP mod is slot 4"
        );
    }

    #[test]
    fn whole_chunks_come_from_the_newest_layer_that_carries_them() {
        // 9020 is one `u16` per record and carries no id.
        let old = db(9020, &[vec![1, 0]]);
        let new = db(9020, &[vec![1, 0], vec![2, 0]]);
        let empty = db(9020, &[]);
        let stack = LayerStack::from_databases(
            Product::DemonsOfThePast,
            vec![
                (Layer::Base, old),
                (Layer::Addon2, new),
                (Layer::Dlc, empty),
            ],
            None,
        )
        .unwrap();
        let (layer, chunk) = stack.top_chunk(9020).unwrap();
        assert_eq!(layer, Layer::Addon2);
        assert_eq!(chunk.count(), 2);
        assert!(stack.is_empty(), "a whole chunk is not keyed");
    }
}
