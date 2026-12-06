// SPDX-License-Identifier: GPL-3.0-or-later
//! sf2-save - OpenForce's own save format for a SpellForce 2 game (`docs/spec/SF2-SAVE.md`).
//!
//! It is **not** the original's `.sav` format, and reading those is not a goal here. A save holds
//! the whole deterministic state of the world and of the script host. Loading is *rebuild and
//! patch* (`SF2-SAVE-REBUILD`): the caller builds the world's static data from the same map and
//! layer stack and the machines from the same scripts, and the saved state is patched in.
//!
//! ```text
//! save(&game, &main, map_bytes)                    -> Vec<u8>
//! info(bytes)                                      -> SaveInfo (product, map, tick, hashes)
//! load(bytes, map_bytes, stack, &mut host.main)    -> GameWorld
//! ```
//!
//! The load checks, in this order: the magic, the version (a newer one is refused before anything
//! else is read), the length and checksum of the payload, that the map and the layers are the
//! saved ones, that the scripts built the same machines, and finally that the rebuilt world and
//! script state hash as the saved ones did. Damaged input is an error, never a panic, and an
//! error leaves the script main as it was.

pub mod campaign;
pub mod skirmish;

pub use campaign::{CampaignError, CampaignGame, Journey, Tutorial};
pub use skirmish::{SkirmishError, SkirmishGame, SkirmishSlot, SlotKind};

use std::error::Error;
use std::fmt;
use std::rc::Rc;

use sf2_data::layers::LayerStack;
use sf2_game::codec::{Codec, CodecError, Reader, Writer};
use sf2_game::{Layer, LoadError, Product, World};
use sf2_script::{GameWorld, GameWorldNotes, RestoreError, ScriptMain, ScriptSnapshot};

/// The first bytes of every save.
pub const MAGIC: [u8; 4] = *b"OF2S";
/// The version this build writes and reads. Raise it with every change of the encoding.
pub const FORMAT_VERSION: u32 = 22;
/// Magic, version, payload length, payload checksum.
const HEADER: usize = 4 + 4 + 8 + 8;

/// Why a save could not be loaded.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SaveError {
    /// The bytes do not start like a save of this format.
    NotASave,
    /// The save was written by a version this build does not read.
    UnsupportedVersion {
        /// The version in the file.
        found: u32,
        /// The version this build reads.
        supported: u32,
    },
    /// The payload is shorter or longer than the header says, or its checksum differs.
    Corrupt(&'static str),
    /// The payload did not decode.
    Damaged(CodecError),
    /// The map the caller gave is not the one the save was made on.
    OtherMap,
    /// The layer stack is not the one the save was made with.
    OtherData,
    /// The world could not be rebuilt from the map.
    World(LoadError),
    /// The script state does not fit the machines built.
    Script(RestoreError),
    /// The rebuilt and patched state does not hash as the saved one: which half.
    StateMismatch(&'static str),
}

impl fmt::Display for SaveError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::NotASave => f.write_str("not an OpenForce SpellForce 2 save"),
            Self::UnsupportedVersion { found, supported } => write!(
                f,
                "save format version {found} is not supported (this build reads {supported})"
            ),
            Self::Corrupt(what) => write!(f, "corrupt save: {what}"),
            Self::Damaged(why) => write!(f, "damaged save: {why}"),
            Self::OtherMap => f.write_str("the save belongs to another map file"),
            Self::OtherData => f.write_str("the save was made with other game data layers"),
            Self::World(why) => write!(f, "the world could not be rebuilt: {why}"),
            Self::Script(why) => why.fmt(f),
            Self::StateMismatch(which) => {
                write!(f, "the restored {which} state differs from the saved one")
            }
        }
    }
}

impl Error for SaveError {}

impl From<CodecError> for SaveError {
    fn from(why: CodecError) -> Self {
        Self::Damaged(why)
    }
}

/// What a save says about itself, read without building anything.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SaveInfo {
    /// The format version.
    pub version: u32,
    /// The release the world was built for: the caller mounts its layer stack.
    pub product: Product,
    /// The layers the stack held, oldest first.
    pub layers: Vec<Layer>,
    /// How many merged database records it held.
    pub db_records: u64,
    /// The length of the map file.
    pub map_len: u64,
    /// The checksum of the map file.
    pub map_hash: u64,
    /// The world's tick.
    pub tick: u64,
    /// [`World::state_hash`] of the saved world.
    pub world_hash: u64,
    /// [`ScriptMain::state_hash`] of the saved script state.
    pub script_hash: u64,
}

/// The computer player's book of a session: the 9006/9008 rows of the stack and the AI files read
/// through the session's file source (`SF2-AI-DATA`, `SF2-AI-BOOK`).
fn read_tech_book(stack: &LayerStack, files: &campaign::Files) -> Result<sf2_ai::TechBook, String> {
    let data = sf2_data::ai::AiData::from_reader(&mut |path| Ok(files(&campaign::file_key(path))))
        .map_err(|why| why.to_string())?;
    Ok(sf2_ai::TechBook::new(stack, &data))
}

/// The checksum of the payload and of the map file: FNV-1a over 64 bits.
#[must_use]
pub fn checksum(bytes: &[u8]) -> u64 {
    bytes.iter().fold(0xcbf2_9ce4_8422_2325_u64, |hash, byte| {
        (hash ^ u64::from(*byte)).wrapping_mul(0x0000_0100_0000_01b3)
    })
}

const PRODUCTS: [Product; 3] = [
    Product::Gold,
    Product::FaithInDestiny,
    Product::DemonsOfThePast,
];

fn put_info(w: &mut Writer, info: &SaveInfo) {
    let product = PRODUCTS.iter().position(|p| *p == info.product);
    w.put(&u8::try_from(product.unwrap_or(0)).unwrap_or(0));
    let layers: Vec<String> = info
        .layers
        .iter()
        .map(|layer| layer.name().to_owned())
        .collect();
    w.put(&layers);
    w.put(&info.db_records);
    w.put(&info.map_len);
    w.put(&info.map_hash);
    w.put(&info.tick);
    w.put(&info.world_hash);
    w.put(&info.script_hash);
}

fn get_info(r: &mut Reader<'_>, version: u32) -> Result<SaveInfo, CodecError> {
    let product = *PRODUCTS
        .get(usize::from(u8::get(r)?))
        .ok_or(CodecError::Invalid("an unknown product"))?;
    let layers = Vec::<String>::get(r)?
        .iter()
        .map(|name| Layer::from_name(name).ok_or(CodecError::Invalid("an unknown layer")))
        .collect::<Result<Vec<_>, _>>()?;
    Ok(SaveInfo {
        version,
        product,
        layers,
        db_records: r.get()?,
        map_len: r.get()?,
        map_hash: r.get()?,
        tick: r.get()?,
        world_hash: r.get()?,
        script_hash: r.get()?,
    })
}

/// Check the container and give the payload and its version.
fn open(bytes: &[u8]) -> Result<(u32, &[u8]), SaveError> {
    let mut r = Reader::new(bytes);
    if r.take(MAGIC.len()).ok() != Some(&MAGIC[..]) {
        return Err(SaveError::NotASave);
    }
    let version: u32 = r
        .get()
        .map_err(|_| SaveError::Corrupt("the header is cut short"))?;
    // Before the rest of the header: a later version may lay it out differently.
    if version != FORMAT_VERSION {
        return Err(SaveError::UnsupportedVersion {
            found: version,
            supported: FORMAT_VERSION,
        });
    }
    let (length, sum): (u64, u64) = r
        .get()
        .map_err(|_| SaveError::Corrupt("the header is cut short"))?;
    if u64::try_from(r.remaining()).ok() != Some(length) {
        return Err(SaveError::Corrupt("the length differs"));
    }
    let payload = bytes
        .get(HEADER..)
        .ok_or(SaveError::Corrupt("the header is cut short"))?;
    if checksum(payload) != sum {
        return Err(SaveError::Corrupt("the checksum differs"));
    }
    Ok((version, payload))
}

/// Save the game: the world (through its adapter) and the script main, tied to the map file the
/// world was built from (`SF2-SAVE-FORMAT`). The AI section is written empty; a game with computer
/// seats saves through [`save_with_ai`].
#[must_use]
pub fn save(game: &GameWorld, main: &ScriptMain, map: &[u8]) -> Vec<u8> {
    save_with_ai(game, main, map, None)
}

/// [`save`] with the computer player's seats and brain state beside the world's clan state
/// (`SF2-SAVE-AI`).
#[must_use]
pub fn save_with_ai(
    game: &GameWorld,
    main: &ScriptMain,
    map: &[u8],
    ai: Option<&sf2_ai::Ai>,
) -> Vec<u8> {
    let world = game.world();
    let mut w = Writer::new();
    put_info(
        &mut w,
        &SaveInfo {
            version: FORMAT_VERSION,
            product: world.product(),
            layers: world.layers().to_vec(),
            db_records: world.db_records() as u64,
            map_len: map.len() as u64,
            map_hash: checksum(map),
            tick: world.tick(),
            world_hash: world.state_hash(),
            script_hash: main.state_hash(),
        },
    );
    world.write_state(&mut w);
    w.put(&game.notes());
    w.put(&main.snapshot());
    // The AI seats and the brain state are not the world's, so they travel in their own section
    // (`SF2-SAVE-AI`); a game with no computer player writes `None`.
    let ai = ai.map(sf2_ai::Ai::state_bytes);
    w.put(&ai);
    let payload = w.finish();

    let mut out = Writer::new();
    out.raw(&MAGIC);
    out.put(&FORMAT_VERSION);
    out.put(&(payload.len() as u64));
    out.put(&checksum(&payload));
    out.raw(&payload);
    out.finish()
}

/// What a save says about itself.
///
/// # Errors
///
/// [`SaveError`] for bytes that are no readable save.
pub fn info(bytes: &[u8]) -> Result<SaveInfo, SaveError> {
    let (version, payload) = open(bytes)?;
    Ok(get_info(&mut Reader::new(payload), version)?)
}

/// Load a save (`SF2-SAVE-REBUILD`). `map` is the map file the game was saved on, `stack` the
/// layer stack of [`SaveInfo::product`], and `main` the script main of a host that has just built
/// the same map (`ScriptHost::build_map`). The returned world holds the saved state, and `main`
/// takes the saved script state; on an error `main` is unchanged. The AI section, when the save
/// carries one, is dropped: a caller with computer seats loads through [`load_with_ai`].
///
/// # Errors
///
/// [`SaveError`] names what did not fit.
pub fn load(
    bytes: &[u8],
    map: &[u8],
    stack: Rc<LayerStack>,
    main: &mut ScriptMain,
) -> Result<GameWorld, SaveError> {
    let rebuilt = rebuild(bytes, map, &stack, main)?;
    let mut game = GameWorld::with_stack(rebuilt.fresh, stack);
    game.restore(rebuilt.world, rebuilt.notes);
    Ok(game)
}

/// [`load`] with the save's AI section taken into the caller's computer player (`SF2-SAVE-AI`):
/// the seats' clocks and the brain state, random stream included, replace those of `ai`. A save
/// without an AI section leaves `ai` as it was.
///
/// # Errors
///
/// [`SaveError`] names what did not fit.
pub fn load_with_ai(
    bytes: &[u8],
    map: &[u8],
    stack: Rc<LayerStack>,
    main: &mut ScriptMain,
    ai: &mut sf2_ai::Ai,
) -> Result<GameWorld, SaveError> {
    let rebuilt = rebuild(bytes, map, &stack, main)?;
    if let Some(bytes) = rebuilt.ai {
        let mut sub = Reader::new(&bytes);
        let book = std::mem::take(&mut ai.brain.book);
        let restored = sf2_ai::Ai::get_state(&mut sub, book)
            .map_err(|_| SaveError::Corrupt("the AI section does not decode"))?;
        if sub.remaining() != 0 {
            return Err(SaveError::Corrupt("bytes after the AI state"));
        }
        *ai = restored;
    }
    let mut game = GameWorld::with_stack(rebuilt.fresh, stack);
    game.restore(rebuilt.world, rebuilt.notes);
    Ok(game)
}

/// The rebuild-and-check half both loaders share: the save's world state patched onto a fresh
/// world, the script main verified, and the raw AI section (still undecoded, so a caller without
/// seats can drop it).
struct Rebuilt {
    /// The world rebuilt from the map and the stack, before the state was patched in.
    fresh: World,
    /// The same world with the saved state (`GameWorld::with_stack` takes the fresh one).
    world: World,
    /// The adapter's notes.
    notes: GameWorldNotes,
    /// The AI section as saved, `None` for a save made without computer seats.
    ai: Option<Vec<u8>>,
}

fn rebuild(
    bytes: &[u8],
    map: &[u8],
    stack: &Rc<LayerStack>,
    main: &mut ScriptMain,
) -> Result<Rebuilt, SaveError> {
    let (version, payload) = open(bytes)?;
    let mut r = Reader::new(payload);
    let info = get_info(&mut r, version)?;
    if u64::try_from(map.len()).ok() != Some(info.map_len) || checksum(map) != info.map_hash {
        return Err(SaveError::OtherMap);
    }
    let parsed = sf2_map::Map::parse(map).map_err(|_| SaveError::OtherMap)?;
    let fresh = World::load(&parsed, stack, info.product).map_err(SaveError::World)?;
    if fresh.layers() != info.layers || fresh.db_records() as u64 != info.db_records {
        return Err(SaveError::OtherData);
    }
    let world = fresh.read_state(&mut r, stack)?;
    let notes: GameWorldNotes = r.get()?;
    let snapshot: ScriptSnapshot = r.get()?;
    let saved_ai: Option<Vec<u8>> = r.get()?;
    if r.remaining() != 0 {
        return Err(SaveError::Corrupt("bytes after the end"));
    }
    if world.tick() != info.tick || world.state_hash() != info.world_hash {
        return Err(SaveError::StateMismatch("world"));
    }
    let before = main.snapshot();
    main.restore(&snapshot).map_err(SaveError::Script)?;
    if main.state_hash() != info.script_hash {
        // `before` was taken from this main, so putting it back cannot fail.
        main.restore(&before).map_err(SaveError::Script)?;
        return Err(SaveError::StateMismatch("script"));
    }
    Ok(Rebuilt {
        fresh,
        world,
        notes,
        ai: saved_ai,
    })
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used, clippy::indexing_slicing)]

    use super::*;

    fn container(version: u32, payload: &[u8]) -> Vec<u8> {
        let mut w = Writer::new();
        w.raw(&MAGIC);
        w.put(&version);
        w.put(&(payload.len() as u64));
        w.put(&checksum(payload));
        w.raw(payload);
        w.finish()
    }

    #[test]
    fn a_future_version_is_refused_before_anything_else_is_read() {
        let refused = Err(SaveError::UnsupportedVersion {
            found: FORMAT_VERSION + 1,
            supported: FORMAT_VERSION,
        });
        assert_eq!(info(&container(FORMAT_VERSION + 1, b"anything")), refused);
        // A later layout of the header: only the magic and the version are there.
        let mut short = MAGIC.to_vec();
        short.extend((FORMAT_VERSION + 1).to_le_bytes());
        assert_eq!(info(&short), refused);
        assert_eq!(
            info(&container(0, b"")),
            Err(SaveError::UnsupportedVersion {
                found: 0,
                supported: FORMAT_VERSION
            })
        );
    }

    #[test]
    fn bytes_that_are_no_save_are_refused() {
        assert_eq!(info(b""), Err(SaveError::NotASave));
        assert_eq!(info(b"OF2"), Err(SaveError::NotASave));
        assert_eq!(info(b"RIFFxxxxxxxx"), Err(SaveError::NotASave));
        assert!(matches!(info(b"OF2S"), Err(SaveError::Corrupt(_))));
        assert!(matches!(
            info(&container(FORMAT_VERSION, b"")),
            Err(SaveError::Damaged(_))
        ));
    }

    #[test]
    fn every_truncation_and_every_changed_byte_of_a_header_only_save_is_refused() {
        let mut w = Writer::new();
        put_info(
            &mut w,
            &SaveInfo {
                version: FORMAT_VERSION,
                product: Product::Gold,
                layers: vec![Layer::Base, Layer::Addon1],
                db_records: 7,
                map_len: 3,
                map_hash: 4,
                tick: 5,
                world_hash: 6,
                script_hash: 8,
            },
        );
        let good = container(FORMAT_VERSION, &w.finish());
        let read = info(&good).unwrap();
        assert_eq!((read.product, read.tick), (Product::Gold, 5));
        assert_eq!(read.layers, [Layer::Base, Layer::Addon1]);
        for cut in 0..good.len() {
            assert!(info(&good[..cut]).is_err(), "cut at {cut}");
        }
        for at in 0..good.len() {
            let mut bad = good.clone();
            bad[at] ^= 0x41;
            assert!(info(&bad).is_err(), "byte {at}");
        }
        let mut longer = good;
        longer.push(0);
        assert!(info(&longer).is_err());
    }
}
