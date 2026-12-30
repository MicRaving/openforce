// SPDX-License-Identifier: GPL-3.0-or-later
//! The art a live view draws with: figure models, their clips and the terrain textures, read
//! from the install's virtual file system (`pak/*.pak`, plus loose files over them).
//!
//! # How a unit becomes a model
//!
//! The engine's figure library (`object/object_figure_init.lua`) registers figure objects under
//! **item ids**: the `sql_item` table gives each item its mesh (`meshmalecold`) and, for body
//! items, the animation set (`animset`); a unit wears items through `unit_equipment` (GameData
//! table 2025), and a creature's `Head` (table 2024 -> 2005 `CreoID`, `creature_parameters`)
//! names a head mesh in `sql_head`. So a unit's figure is the meshes of its equipped items whose
//! name starts with `figure_`, plus its head, all skinned on the rig that ships under the mesh's
//! own name (`animation/<mesh>.bor`, `skinning/b20/<mesh>.{msb,bsi}`). The clips are
//! `animation/<animset>_<name>.bob`; an item without an `animset` falls back to the mesh name
//! (the library's `QuickRegister`).
//!
//! `script/sql_item.lua` and `sql_head.lua` ship as Lua 4.0 bytecode; `sf-lua` runs them.
//!
//! # Terrain
//!
//! A cell's post-blend tile id indexes the map's tile table (chunk `0x3`, 14-byte entries,
//! MAP-01-05); byte 0 is the entry's texture slot (`1..=31` base slots, `32..=62` the edge
//! variants of the same), and chunk `0x4`'s first 32 bytes map a slot to the number of a
//! `texture/landscape_island_<number>_<kind>.dds` base map. See [`Art::landscape_texture`].

use crate::anim::Animation;
use crate::error::{err, ErrorKind, R};
use crate::figure_anim::{ClipKind, Grip};
use crate::movie_library::{MovieLibraries, MovieLibrary, MovieRow};
use crate::objects::FIGURE_SHADOW_DEFAULT;
use crate::scene::TextureData;
use sf_data::Database;
use sf_io::vfs::Vfs;
use std::cell::RefCell;
use std::collections::BTreeMap;
use std::path::PathBuf;
use std::time::Instant;

/// The meshes and animation set that make a figure.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub struct Recipe {
    /// Mesh stems, body first.
    pub meshes: Vec<String>,
    /// The animation set (`<animset>_idle.bob` ...); empty when the library gave none.
    pub animset: String,
    /// Rigid equipment meshes (weapons, shields, helmets) hung on a named bone of the body.
    pub attachments: Vec<Attachment>,
    /// The goods a civilian worker can carry home (`RegisterGood`,
    /// `object/object_equipment_init.lua`), one mesh per good, all hung on a bone.
    pub carry: Vec<CarryArt>,
    /// What the figure holds: picks the attack clip.
    pub grip: Grip,
    /// The body item's registered reference scale, in percent (`0x007DB542` reads it off the
    /// figure's body object, `CDrwObject +0x24`): the race's `equipmentscaling` when the body
    /// item registered with a race, else 100. The numerator of every attachment's
    /// [`Attachment::item_scale`] factor; the body mesh itself always draws at the record
    /// scale (the factor of its own slot is `body/body` = 1).
    pub body_scale: u16,
    /// The body mesh's **select size** (FIG-STAT-T9), in percent of a cell: the library's
    /// `GetShadowSize(t.mesh.male)` of the registered body item, `object_figure_init.lua`'s
    /// table - `hero` 100 for every hero body (the avatar's and the rune heroes'), `_titan_` 200
    /// for a titan, `default` 120 when no key occurs in the name. A mark size, never a body
    /// scale: the ring is [`crate::objects::figure_select_ring_radius`] of it times the record
    /// scale, and the work/fight offset half of it.
    pub select_size: u16,
    /// The figure object the chest slot names asks for additional skins (`additionalskins`,
    /// `SetAdditionalSkinsNeeded` 0x00871FB0): a hero chest (category 1, sub-category 2), a hero
    /// robe (10), or no chest item on a hero body (the naked default, id 0). The detail view
    /// frames such a figure with the fixed hero window (0x00A31E20, UI-01-119).
    pub additional_skins: bool,
}

/// One carried good's mesh and the bone it hangs on (`RegisterGood`).
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub struct CarryArt {
    /// The sim's good byte (`sf_game::rts::good`).
    pub good: u8,
    pub mesh: String,
    pub mount: Mount,
}

/// Where on the body a rigid equipment mesh hangs. Every skeleton names these bones
/// `<rig> R Hand weapon`, `<rig> L Hand weapon`, `<rig> L Forearm shield` and `<rig> Head`
/// (`animation/*.bor`).
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Mount {
    RightHand,
    LeftHand,
    LeftForearm,
    Head,
    /// The upper back (`Bip01 Spine1`): what lies across the shoulders (a log, a net).
    Spine1,
    /// The hips (`Bip01 Pelvis`): what is held in front at the belly (stone, meat, a vial).
    Pelvis,
}

impl Mount {
    /// The bone-name suffix of the mount.
    pub fn bone_suffix(self) -> &'static str {
        match self {
            Mount::RightHand => " R Hand weapon",
            Mount::LeftHand => " L Hand weapon",
            Mount::LeftForearm => " L Forearm shield",
            Mount::Head => " Head",
            Mount::Spine1 => " Spine1",
            Mount::Pelvis => " Pelvis",
        }
    }
}

/// One rigid equipment mesh and its mount.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub struct Attachment {
    pub mesh: String,
    pub mount: Mount,
    /// The `sql_item` id the mesh is worn for: the equipment object whose effects
    /// (`object_equipment_init.lua`'s `AttachEffect`) draw in this mesh's frame.
    pub item: u16,
    /// The item's chunk-2015 `WeaponMaterial` foreign key (RENDER-01-24): 5 `Metal` and
    /// 6 `MagicMetal` make the mesh metal, the other values make it explicitly not metal.
    /// 0 when the item has no weapon row (a shield, a helmet, a chest, ...), so the mesh name
    /// and then the texture name label it.
    pub weapon_material: u16,
    /// The percent the engine scales this mesh by, relative to the body's own reference
    /// (`0x007DADE0` divides the body object's reference scale by this slot object's, the
    /// `fdivr` at `0x007DAF03`): the item's race's `equipmentscaling` (sql_race.lua) when the
    /// item registered with a race, else 100. Equipment is authored at its race's size and
    /// normalised to the body it is worn by.
    pub item_scale: u16,
}

/// The hero's look from the creation screen (FIG-STAT-T3): the head of chunk 2049 (`1..=32`)
/// and the sex. The simulation does not keep them on the figure, so the caller passes them in.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct HeroLook {
    pub head: u16,
    pub female: bool,
}

impl Default for HeroLook {
    fn default() -> Self {
        Self {
            head: 1,
            female: false,
        }
    }
}

/// The mesh the item library gives a body that is not drawn (`system_element_invis`, mode 1
/// additive at opacity 0, one triangle): the garrison shooter's body item 2323.
const INVISIBLE_BODY_MESH: &str = "system_element_invis";

/// The prefix a `sql_item` row's mesh carries when it is a figure body part (`figure_*`): the
/// dressing test for "this slot holds a body mesh", not a proxy for a unit or a map.
const FIGURE_MESH_PREFIX: &str = "figure_";

/// The extension a texture `<stem>` is stored under, in probe order.
///
/// The compressed `.ktx2` comes first: it is the one form this renderer reads as the GPU's own
/// blocks without a decode ([`Art::texture_from_bytes`]), and it is what a mod ships when it
/// replaces a texture. The install has no KTX2 file at all, so this place cannot change which
/// file the base game picks; it is what lets a mod's `<stem>.ktx2` shadow the base game's
/// `<stem>.dds` - the two are different keys, so the mount order alone (the later mount wins,
/// `docs/MODS.md` §4) cannot decide between them and the probe order does. `.dds` then `.tga`
/// after it are the engine's own order (FORMATS §10).
const TEXTURE_EXTENSIONS: [&str; 3] = ["ktx2", "dds", "tga"];

/// The stem of a texture name: a trailing `.ktx2`, `.dds` or `.tga` dropped, so a caller may pass
/// the file name the data gave (`landscape_island_03_grass.dds`) or the bare stem.
fn texture_stem(name: &str) -> &str {
    name.strip_suffix(".ktx2")
        .or_else(|| name.strip_suffix(".dds"))
        .or_else(|| name.strip_suffix(".tga"))
        .unwrap_or(name)
}

/// The environment variable that sends the missing/undecodable asset lines to a file instead of
/// stderr (a scenario's output is a tail, so a full log needs a file).
pub const ASSET_LOG_ENV: &str = "OPENFORCE_ASSET_LOG";

/// How many model-file lookups `Art::parsed` made, and how many missed (LOG-MISSES: counts,
/// not times - the load's probe volume, read by the probe's `render.art_lookups`).
pub static MODEL_LOOKUPS: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
pub static MODEL_MISSES: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);

/// `($lookups, $misses)` since the process began.
pub fn model_lookup_counts() -> (u64, u64) {
    use std::sync::atomic::Ordering::Relaxed;
    (MODEL_LOOKUPS.load(Relaxed), MODEL_MISSES.load(Relaxed))
}

/// Print `message` once per `key` for the process: a missing or undecodable asset is one fact,
/// however many frames ask for it (MOD-02-38: the log names it, nothing panics). With
/// [`ASSET_LOG_ENV`] set, the line is appended to that file instead.
pub(crate) fn log_once(key: &str, message: &str) {
    use std::sync::{Mutex, OnceLock};
    static SAID: OnceLock<Mutex<std::collections::BTreeSet<String>>> = OnceLock::new();
    let said = SAID.get_or_init(|| Mutex::new(std::collections::BTreeSet::new()));
    let Ok(mut said) = said.lock() else {
        return;
    };
    if !said.insert(key.to_string()) {
        return;
    }
    match std::env::var_os(ASSET_LOG_ENV).filter(|v| !v.is_empty()) {
        Some(path) => {
            use std::io::Write;
            if let Ok(mut file) = std::fs::OpenOptions::new()
                .create(true)
                .append(true)
                .open(&path)
            {
                let _ = writeln!(file, "{message}");
            }
        }
        None => eprintln!("{message}"),
    }
}

/// The file names a texture stem is read under, in order: the bare name under each of
/// [`TEXTURE_EXTENSIONS`], then the shipped mip levels from the highest down, `.tga` before `.dds`
/// (the engine's own order, FORMATS §10).
fn texture_probe_names(stem: &str) -> Vec<String> {
    let bare = texture_stem(stem);
    let mut names: Vec<String> = TEXTURE_EXTENSIONS
        .into_iter()
        .map(|ext| format!("{bare}.{ext}"))
        .collect();
    for level in (0..=12).rev() {
        for ext in ["tga", "dds"] {
            names.push(format!("{bare}_l{level}.{ext}"));
        }
    }
    names
}

/// One `sql_item` row, as far as dressing goes.
#[derive(Clone, Debug)]
struct ItemArt {
    male: String,
    female: String,
    animset: String,
    subcat: u8,
    category: u8,
    /// The `sql_item` row's `race`: the race whose `equipmentscaling` the engine registers the
    /// item's figure mesh with (`SetReferenceScale`, `object_figure_init.lua`). 0 for the hero
    /// rig's clothes, which are authored for the human body.
    race: u16,
    /// Chunk 2015 `WeaponMaterial` (`ITEM-01-10`): the only per-item material word the data
    /// has. 0 when the item is not a weapon.
    weapon_material: u16,
}

impl ItemArt {
    fn mesh(&self, female: bool) -> &str {
        if female && !self.female.is_empty() {
            &self.female
        } else {
            &self.male
        }
    }

    /// A shield (category 1, sub-category 9).
    fn is_shield(&self) -> bool {
        self.category == 1 && self.subcat == SUB_SHIELD
    }
}

/// The woman's mesh of a hero garment whose row names none, or names the man's again
/// (FIG-STAT-T4 8d): the man's mesh name with the sex swapped. 39 rows of the NPC dress (3310 to
/// 3410) are so, and every one of these meshes ships. Ours: the original draws the man's mesh on
/// a woman, skinned to the man's bones, which tears it.
fn woman_twin(male: &str, female: &str) -> Option<String> {
    let garment = male.strip_prefix("figure_hero_male_")?;
    (female.is_empty() || female == male).then(|| format!("figure_hero_female_{garment}"))
}

/// Whether the install ships the figure mesh `m`, skinned or rigid.
fn mesh_ships(vfs: &Vfs, m: &str) -> bool {
    ["skinning/b20", "mesh"]
        .iter()
        .any(|dir| vfs.resolve(&format!("{dir}/{m}.msb")).is_some())
}

/// `sql_item` sub-categories of category 1 that dress a hero body (`object_figure_init.lua`).
const SUB_CHEST: u8 = 2;
const SUB_ROBE: u8 = 10;
/// Category 1's ordinary figure body (`object_figure_init.lua`): workers, recruits, guards,
/// militia, elites and siege crews. `object_figure_init.lua` renames its mesh under the four
/// owner-colour variants; heroes (chest 2, robe 10) are not in this sub-category.
const SUB_FIGURE_BODY: u8 = 13;
const SUB_LEGS: u8 = 3;
const SUB_SHIELD: u8 = 9;

/// The equipment slots of a figure record (FIG-STAT-T2/T3).
const SLOT_HEAD: usize = 0;
const SLOT_RIGHT: usize = 1;
const SLOT_CHEST: usize = 2;
const SLOT_LEFT: usize = 3;
const SLOT_LEGS: usize = 5;

/// What the texture loads served: the loading log's texture phase
/// (`docs/spec/RENDER-01-22.md`). Counted by [`Art::texture`], [`Art::texture_at`] and the
/// decoded-only loaders, read by whoever builds the scene.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct TextureStats {
    /// Textures that came back as the shipped blocks (no decode, no CPU mips).
    pub native: u32,
    /// Of those, the ones that came from the curated game folder (KTX2).
    pub curated: u32,
    /// Bytes the shipped block form holds — what the GPU takes for them.
    pub block_bytes: u64,
    /// Textures decoded to RGBA8 (Targas, uncompressed DDS, cut-outs).
    pub decoded: u32,
    /// Bytes the decoded mip 0 holds.
    pub decoded_bytes: u64,
    /// Time in the decode and the block scan, over every probe that read bytes.
    pub decode_nanos: u64,
}

impl TextureStats {
    /// Textures loaded, either form.
    pub fn textures(&self) -> u32 {
        self.native + self.decoded
    }

    /// Bytes the loaded textures hold on the CPU.
    pub fn bytes(&self) -> u64 {
        self.block_bytes + self.decoded_bytes
    }

    /// Add `other`'s loads to these (perf-r47: the verdicts' readers decode on threads of their
    /// own, and their numbers belong to the same build's texture line).
    fn add(&mut self, other: &TextureStats) {
        self.native = self.native.saturating_add(other.native);
        self.curated = self.curated.saturating_add(other.curated);
        self.block_bytes = self.block_bytes.saturating_add(other.block_bytes);
        self.decoded = self.decoded.saturating_add(other.decoded);
        self.decoded_bytes = self.decoded_bytes.saturating_add(other.decoded_bytes);
        self.decode_nanos = self.decode_nanos.saturating_add(other.decode_nanos);
    }
}

/// The two tiers a texture's bytes come from, as the read-ahead's threads see them: the curated
/// game folder (a snapshot of its listings) and the install's virtual file system (shared). A
/// texture's name is all either needs.
struct SourceLookup<'a> {
    curated: &'a crate::curated::CuratedTextures,
    vfs: &'a Vfs,
}

thread_local! {
    /// The archive handle this thread last read through: the read-ahead asks for hundreds of
    /// files from the same few archives, and `read_virtual`'s own `read_at` opens the archive
    /// afresh for every one of them. The read-ahead's threads live for one fill, so the handles
    /// close with them.
    static HELD_ARCHIVE: RefCell<Option<(std::path::PathBuf, std::fs::File)>> =
        const { RefCell::new(None) };
}
impl SourceLookup<'_> {
    /// The curated file's bytes when the folder has one (the build parses them into blocks),
    /// else the install's own file's bytes. A curated file that does not parse is a miss, as
    /// the direct read treats it: the install's file answers instead.
    fn bytes(&self, name: &str) -> crate::texture_source::Answer {
        if !name.contains(['/', '\\']) {
            if let Some((path, source)) = self.curated.path_of(name) {
                match self.curated.read_file(&path) {
                    Ok(bytes) if sf_image::ktx2::Ktx2Image::is_ktx2(&bytes) => {
                        // The zstd inflate is the expensive half of the load: it runs here, on
                        // the reader's thread, not on the build's.
                        match crate::curated::blocks_of(&bytes) {
                            Ok(blocks) => {
                                if source == crate::curated::Source::Hd {
                                    crate::curated::CuratedTextures::count_hd();
                                } else {
                                    crate::curated::CuratedTextures::count_converted();
                                }
                                return Ok(crate::texture_source::Fetched::Blocks(blocks));
                            }
                            Err(e) => eprintln!(
                                "curated: {} unusable ({e}); reading the shipped texture",
                                path.display()
                            ),
                        }
                    }
                    Ok(_) => eprintln!(
                        "curated: {} unusable (not KTX2); reading the shipped texture",
                        path.display()
                    ),
                    Err(e) => eprintln!(
                        "curated: {} unusable ({e}); reading the shipped texture",
                        path.display()
                    ),
                }
            }
        }
        /// The read-ahead's reader: the archive handle this thread last read through.
        struct Through<'a>(&'a mut Option<(std::path::PathBuf, std::fs::File)>);
        impl sf_io::vfs::ArchiveReader for Through<'_> {
            fn read(
                &mut self,
                path: &std::path::Path,
                offset: u64,
                len: u32,
            ) -> crate::error::R<Vec<u8>> {
                read_through(self.0, path, offset, len)
            }
        }
        // Neither curated folder served this name: the install's own file answers (the raw tier).
        crate::curated::CuratedTextures::count_raw();
        HELD_ARCHIVE.with(|held| {
            let mut held = held.borrow_mut();
            self.vfs
                .read_virtual_with(&format!("texture/{name}"), &mut Through(&mut held))
                .map(crate::texture_source::Fetched::Raw)
                .map_err(|e| e.to_string())
        })
    }
}

/// Read `len` bytes at `offset` of `path` through `held`, opening the file (and keeping it for
/// the next read) when it is not the one held. The bytes are [`sf_io::vfs`]'s own read.
fn read_through(
    held: &mut Option<(std::path::PathBuf, std::fs::File)>,
    path: &std::path::Path,
    offset: u64,
    len: u32,
) -> crate::error::R<Vec<u8>> {
    use std::io::{Read, Seek, SeekFrom};
    let io = |e: std::io::Error| {
        crate::error::err(
            crate::error::ErrorKind::Io,
            format!("read {} at {offset}: {e}", path.display()),
        )
    };
    if held.as_ref().is_none_or(|(p, _)| p != path) {
        let file = std::fs::File::open(path).map_err(io)?;
        *held = Some((path.to_path_buf(), file));
    }
    let Some((_, file)) = held.as_mut() else {
        return Err(crate::error::err(
            crate::error::ErrorKind::Io,
            format!("read {}: no handle", path.display()),
        ));
    };
    // The length comes from the PAK entry table: refuse a span past the file before
    // reserving it (the VFS's index check is a snapshot of the mount, and this sink reads
    // through a caller-held handle). Audit 2026-12-12, P1.
    let file_len = file.metadata().map_err(io)?.len();
    if offset
        .checked_add(u64::from(len))
        .is_none_or(|end| end > file_len)
    {
        return Err(crate::error::err(
            crate::error::ErrorKind::Io,
            format!(
                "read {} at {offset} ({len} bytes): past the end ({file_len} bytes)",
                path.display()
            ),
        ));
    }
    file.seek(SeekFrom::Start(offset)).map_err(io)?;
    let mut buf = vec![0u8; len as usize];
    file.read_exact(&mut buf).map_err(io)?;
    Ok(buf)
}

impl Drop for Art {
    fn drop(&mut self) {
        // A read-ahead blocked on its budget would otherwise outlive the art it reads for. The
        // verdicts' job is shared with this art's clones (perf-r47): a clone's drop only lets its
        // handle go, and the build waits for the job itself (`Art::end_read_ahead`).
        if let Some(old) = self.prefetch.borrow_mut().take() {
            old.cancel();
        }
        let _ = self.verdicts_job.borrow_mut().take();
    }
}

/// The look-ahead of a read-ahead whose names may be asked for much later.
const ASYNC_READ_AHEAD_BUDGET: usize = 64 << 20;

/// The install's art.
/// The art of an install. Its lookups are single-threaded (the stats and the curated folder are
/// `RefCell`s), but a copy is a handle to the same tables: the window's streaming upload
/// ([`Art::source_bytes`]) reads through one while the game holds the original (PERF-01-RAM).
#[derive(Clone)]
pub struct Art {
    /// The object and building libraries, read once and copied to each later asker
    /// ([`crate::objects::ObjectLibrary::load`]; PERF-01-100). Shared by the art's
    /// clones.
    pub(crate) object_library: std::sync::Arc<std::sync::OnceLock<crate::objects::ObjectLibrary>>,
    vfs: std::sync::Arc<Vfs>,
    /// The mods folder the run mounts its mods from (`sf_mod::mods_root`): a texture the VFS
    /// serves from a mount under it is a **mod's** file, which wins over the curated copy of the
    /// base game ([`Art::mod_texture_bytes`], MOD-02-42, MOD-02-56).
    mods_root: Option<PathBuf>,
    /// Category-1 items (the wearable ones) by item id.
    items: BTreeMap<u16, ItemArt>,
    /// Head id -> (male mesh, female mesh) of `sql_head`.
    heads: BTreeMap<u16, (String, String)>,
    /// Unit id -> its `(slot, item)` rows of `unit_equipment`.
    unit_items: BTreeMap<u16, Vec<(u8, u16)>>,
    unit_head: BTreeMap<u16, u16>,
    /// Units whose creature row has `Flags` bit 0 (FEMALE): they wear the female meshes.
    unit_female: std::collections::BTreeSet<u16>,
    /// Unit id -> its draw scale: the creature row's `Scaling` (clamped to [50,200] percent,
    /// / 100, per the engine's `0x007DA4B0` on the record's `+0x205` word). This alone scales
    /// the body — the race's `equipmentscaling` is **not** in it (FIG-STAT-T4 rule 6). 100 is
    /// authored size. The avatar (unit 0) is absent and defaults to 1.0.
    unit_scale: BTreeMap<u16, f32>,
    /// Unit id -> the same record scale, named for its other reader: the factor the walk clock
    /// divides the drawn ground by (`0x007D9BD0` -> `0x007DA4B0`), so a scaled figure's walk
    /// clip keeps its stride. 1.0 for the avatar and for units with no row.
    unit_clip_scale: BTreeMap<u16, f32>,
    /// Race number -> `equipmentscaling` percent (`script/sql_race.lua`): the reference scale
    /// an item of that race registers its mesh with. The numerator/denominator of the
    /// attachments' cross-race normalisation (FIG-STAT-T4 rule 6).
    race_scale: BTreeMap<u16, u16>,
    /// Landscape number -> texture path.
    landscape: BTreeMap<u16, String>,
    /// The texture loads so far (scene builds are single-threaded on this `&Art`).
    stats: RefCell<TextureStats>,
    /// The curated game folder's textures (HD -> converted -> the install's own).
    curated: RefCell<crate::curated::CuratedTextures>,
    /// The textures a build asked for up front, read ahead of it (PERF-01, perf-r44).
    prefetch: RefCell<Option<crate::texture_source::Shared>>,
    /// The streaming load ([`Art::set_streaming`]): textures answer with their shape only.
    streaming: std::cell::Cell<bool>,
    /// The texel-only verdicts read ahead on the build's threads, by texture name (perf-r47): a
    /// streaming build asks for one per texture inside its loops, and the verdicts need a decode.
    /// A clone of the art shares this table (a handle, like the rest of the clone).
    verdicts: RefCell<VerdictTable>,
    /// The read-ahead of those verdicts, so the build can wait for it at the end.
    verdicts_job: RefCell<Option<std::sync::Arc<VerdictJob>>>,
    /// What the figure models read, kept for the next model that reads it (hitch-final): the
    /// variants of one unit (a worker with another tool or good) share their body, textures and
    /// movies, and each used to decode them again. Shared by the art's clones.
    figures: std::sync::Arc<std::sync::Mutex<FigureCache>>,
}

/// The most texture bytes [`FigureCache`] keeps that **nothing else holds**. A texture a model
/// or the scene also holds is one shared buffer and costs the cache nothing (PERF-01-90).
const FIGURE_TEXTURE_CACHE_BYTES: usize = 256 << 20;

/// The movies a figure library gets from another one ([`crate::carried_clip`], ours), shared by
/// every model of the library; empty until they are made.
pub type CarriedClips = std::sync::Arc<std::sync::OnceLock<BTreeMap<ClipKind, Vec<Animation>>>>;

/// The textures and movies the figure models read, by name ([`Art::figure_texture`],
/// [`Art::clip_for`], [`Art::variant_clips`]).
#[derive(Default)]
struct FigureCache {
    textures: std::collections::HashMap<String, Option<TextureData>>,
    /// Every decoded texture somebody may still hold, by file name: a second load of the file
    /// takes the holder's buffer instead of reading it again (PERF-01-90).
    held: std::collections::HashMap<String, crate::scene::WeakTexture>,
    /// The streamed answers by file name (shape and verdicts, no pixels): the probe reads the
    /// whole pack entry, so each file is probed once (PERF-01-91).
    shapes: std::collections::HashMap<String, Option<TextureData>>,
    /// The movies converted so far, by path ([`Art::movie`]); kept, like the clips that share
    /// their keys.
    movies: std::collections::HashMap<String, Option<Animation>>,
    /// A lock per texture name being loaded: the pool's other threads that ask for the same
    /// file wait for the first one's answer instead of reading it too (PERF-01-91).
    loading: std::collections::HashMap<String, std::sync::Arc<std::sync::Mutex<()>>>,
    /// The meshes, rigs and movies parsed so far, by path ([`Art::msb`], [`Art::bor`],
    /// [`Art::bob`]): dropped with the figure textures when a load is over.
    parsed: std::collections::HashMap<String, Option<Parsed>>,
    /// How many textures were really read and decoded (the cache's misses).
    decodes: u64,
    clips: std::collections::HashMap<(String, ClipKind, Grip), Option<Animation>>,
    variants: std::collections::HashMap<(String, ClipKind), Vec<Animation>>,
    /// The movies carried over from other libraries, by the library that gets them
    /// ([`Art::carried_clips`]).
    carried: std::collections::HashMap<String, CarriedClips>,
    /// The libraries of `object_figure_init.lua` ([`Art::movie_libraries`]).
    libraries: Option<std::sync::Arc<MovieLibraries>>,
}

/// The verdicts of a converted file's `OFVerdicts` key as the scene holds them.
fn key_verdicts(v: sf_image::TexelVerdicts) -> crate::scene::TexelVerdicts {
    crate::scene::TexelVerdicts {
        fully_opaque: v.fully_opaque,
        translucent_sheet: v.translucent_sheet,
        cut_out: v.cut_out,
        ground_decal: v.ground_decal,
        black_sheet: v.black_sheet,
    }
}

/// A parsed file of [`FigureCache::parsed`].
type Parsed = std::sync::Arc<dyn std::any::Any + Send + Sync>;

/// The verdicts a read-ahead has stored so far, by texture name, shared with the art's clones.
type VerdictTable = std::sync::Arc<
    std::sync::Mutex<std::collections::HashMap<String, Option<crate::scene::TexelVerdicts>>>,
>;

/// A running read-ahead of texture verdicts (perf-r47).
#[derive(Default)]
struct VerdictJob {
    /// Set when the readers are done (or cancelled).
    done: std::sync::atomic::AtomicBool,
    /// What the readers' own decodes cost (perf-r47): each reader holds a clone of the art, so
    /// its `TextureStats` would be dropped with it. Folded into the build's texture line by
    /// [`Art::end_read_ahead`].
    stats: std::sync::Mutex<TextureStats>,
}

impl VerdictJob {
    /// Wait for the readers, at most `limit` (a reader that is slow must not hang the build).
    fn wait(&self, limit: std::time::Duration) {
        let started = Instant::now();
        while !self.done.load(std::sync::atomic::Ordering::Acquire) {
            if started.elapsed() > limit {
                eprintln!("sf-render: the verdicts read ahead did not finish");
                return;
            }
            std::thread::sleep(std::time::Duration::from_millis(1));
        }
    }

    /// Take the readers' decode totals.
    fn take_stats(&self) -> TextureStats {
        match self.stats.lock() {
            Ok(mut total) => std::mem::take(&mut *total),
            Err(_) => TextureStats::default(),
        }
    }
}

/// Put the install's archives in the engine's mount order: `pak\sf%d.pak` for the number
/// ascending (0x00577B20, FORMATS 3.4), so `sf2` mounts before `sf10` and a later archive's
/// file shadows an earlier one. A plain name sort mounts `sf8`/`sf9` after `sf32` and lets the
/// base game's mesh shadow the patch's: a head mesh then meets the patch's texture, which is
/// stored the other way up (FIG-STAT-T4 rule 8). Names without a number come last, by name.
pub fn sort_paks(paks: &mut [std::path::PathBuf]) {
    sf_io::pak::sort_mount_order(paks);
}

pub(crate) fn lua_table(vfs: &Vfs, name: &str) -> R<Vec<(sf_lua::Value, sf_lua::Value)>> {
    let bytes = vfs.read_virtual(name)?;
    let mut state = sf_lua::State::new();
    sf_lua::install(&mut state);
    let out = if bytes.first() == Some(&0x1b) {
        sf_lua::run_bytecode(&mut state, name, &bytes)
    } else {
        sf_lua::run(&mut state, name, &bytes)
    }
    .map_err(|e| err(ErrorKind::Parse, format!("{name}: {e}")))?;
    let table = out
        .first()
        .and_then(sf_lua::Value::as_table)
        .ok_or_else(|| err(ErrorKind::Schema, format!("{name} returns no table")))?;
    let pairs = table.borrow().pairs();
    Ok(pairs)
}

pub(crate) fn field(table: &sf_lua::Value, name: &str) -> Option<String> {
    let t = table.as_table()?;
    let v = t.borrow().raw_get(&sf_lua::Value::str(name));
    let s = v.to_bytes()?;
    Some(String::from_utf8_lossy(&s).into_owned())
}

pub(crate) fn number_field(table: &sf_lua::Value, name: &str) -> Option<f64> {
    table
        .as_table()?
        .borrow()
        .raw_get(&sf_lua::Value::str(name))
        .as_number()
}

/// A ground picture ([`Art::ground_file`]); the texture's name is the file it came from.
#[derive(Clone, Debug)]
pub struct GroundFile {
    pub data: TextureData,
    /// The rows run bottom first, as the engine reads a chart level (0x008A13C0 and 0x008A0ED0:
    /// `ORIGIN_BOTTOMLEFT`): a level's decoded picture is its `.dds` upside down (all 238 shipped
    /// pairs), so a copy made from one is drawn with `v` turned round.
    pub mirrored: bool,
}

impl GroundFile {
    /// The file's own blocks; `None` when they are not a square power of two whose chain reaches
    /// the last whole block (the caller decodes the file then).
    fn blocks(name: String, blocks: sf_image::BlockImage) -> Option<GroundFile> {
        let side = blocks.width;
        let whole = crate::ground_bc7::block_level_count(side, blocks.height) as usize;
        if blocks.height != side || !side.is_power_of_two() || blocks.levels.len() < whole {
            return None;
        }
        let data = TextureData::from_blocks(name, blocks).ok()?;
        Some(GroundFile {
            data,
            mirrored: false,
        })
    }

    /// The picture decoded, its rows top first (`v` 0 is the first row): the form a CPU reader
    /// takes (the editor's terrain).
    pub fn upright(&self) -> Option<TextureData> {
        let mut texels = self.data.texels().ok()?.into_owned();
        if self.mirrored {
            texels = flipped_rows(&texels, self.data.width as usize);
        }
        Some(TextureData {
            name: self.data.name.clone(),
            width: self.data.width,
            height: self.data.height,
            pixels: crate::scene::TexturePixels::rgba(texels),
            verdicts: None,
        })
    }
}

/// An RGBA8 picture's rows in the reverse order.
fn flipped_rows(rgba8: &[u8], width: usize) -> Vec<u8> {
    rgba8
        .chunks_exact((width * 4).max(1))
        .rev()
        .flatten()
        .copied()
        .collect()
}

impl Art {
    /// Open the install's base data (the paks, or a packed install's `base.ofpak`) and read the
    /// figure library tables.
    pub fn open(install: &std::path::Path, db: &Database) -> R<Art> {
        let mut vfs = Vfs::new();
        sf_assets::gamedata::mount_install_base(&mut vfs, install, "")
            .map_err(|e| err(ErrorKind::Io, format!("{}: {e}", install.display())))?;
        Self::from_vfs(vfs, db)
    }

    /// Build from an already mounted file system.
    pub fn from_vfs(vfs: Vfs, db: &Database) -> R<Art> {
        let mut items = BTreeMap::new();
        for (k, v) in lua_table(&vfs, "script/sql_item.lua")? {
            let Some(id) = k.as_number() else {
                continue;
            };
            let mesh = |name: &str| field(&v, name).filter(|m| m != "<undefined>");
            let male = mesh("meshmalecold").unwrap_or_default();
            let female = mesh("meshfemalecold").unwrap_or_default();
            if male.is_empty() && female.is_empty() {
                continue;
            }
            let female = woman_twin(&male, &female)
                .filter(|twin| mesh_ships(&vfs, twin))
                .unwrap_or(female);
            items.insert(
                id as u16,
                ItemArt {
                    male,
                    female,
                    animset: field(&v, "animset").unwrap_or_default(),
                    subcat: number_field(&v, "subcat").unwrap_or(0.0) as u8,
                    category: number_field(&v, "cat").unwrap_or(0.0) as u8,
                    race: number_field(&v, "race").unwrap_or(0.0) as u16,
                    weapon_material: 0,
                },
            );
        }
        // The item's own material word (RENDER-01-24, ITEM-01-10): chunk 2015's
        // `WeaponMaterial` is a foreign key into chunk 2064. The engine reads the column into
        // the figure's weapon block (0x0068B986/0x0068BF63) and no render state; this renderer
        // reads it here, per item, as the first label of the worn mesh.
        if let Some(t) = db.table(2015) {
            for r in t.iter() {
                let (Some(id), Some(material)) = (r.u16("ItemID"), r.u16("WeaponMaterial")) else {
                    continue;
                };
                if let Some(item) = items.get_mut(&id) {
                    item.weapon_material = material;
                }
            }
        }
        let mut heads = BTreeMap::new();
        for (k, v) in lua_table(&vfs, "script/sql_head.lua")? {
            if let Some(id) = k.as_number() {
                let mesh = |name: &str| field(&v, name).filter(|m| m != "<undefined>");
                heads.insert(
                    id as u16,
                    (
                        mesh("meshmale").unwrap_or_default(),
                        mesh("meshfemale").unwrap_or_default(),
                    ),
                );
            }
        }
        let mut unit_items: BTreeMap<u16, Vec<(u8, u16)>> = BTreeMap::new();
        if let Some(t) = db.table(2025) {
            let mut rows: Vec<(u16, u8, u16)> = t
                .iter()
                .filter_map(|r| Some((r.u16("UnitID")?, r.u8("SlotType")?, r.u16("ItemID")?)))
                .collect();
            rows.sort();
            for (unit, slot, item) in rows {
                unit_items.entry(unit).or_default().push((slot, item));
            }
        }
        let creo_head: BTreeMap<u16, u16> = db
            .table(2005)
            .map(|t| {
                t.iter()
                    .filter_map(|r| Some((r.u16("CreoID")?, r.u16("Head")?)))
                    .collect()
            })
            .unwrap_or_default();
        let creo_female: std::collections::BTreeSet<u16> = db
            .table(2005)
            .map(|t| {
                t.iter()
                    .filter_map(|r| Some((r.u16("CreoID")?, r.u8("Flags")?)))
                    .filter(|(_, flags)| flags & 1 != 0)
                    .map(|(id, _)| id)
                    .collect()
            })
            .unwrap_or_default();
        let mut unit_female = std::collections::BTreeSet::new();
        let creo_scale: BTreeMap<u16, u16> = db
            .table(2005)
            .map(|t| {
                t.iter()
                    .filter_map(|r| Some((r.u16("CreoID")?, r.u16("Scaling")?)))
                    .collect()
            })
            .unwrap_or_default();
        // Race -> equipmentscaling (percent) from `script/sql_race.lua`: the reference scale
        // an item of that race registers its mesh with (`SetReferenceScale`,
        // object_figure_init.lua line 254 for figure meshes, object_equipment_init.lua line 15
        // for equipment meshes). It normalises equipment between races; it does not scale the
        // body (see [`Attachment::item_scale`]).
        let mut race_scale: BTreeMap<u16, u16> = BTreeMap::new();
        if let Ok(rows) = lua_table(&vfs, "script/sql_race.lua") {
            for (k, v) in rows {
                if let Some(race) = k.as_number() {
                    if let Some(e) = number_field(&v, "equipmentscaling") {
                        race_scale.insert(race as u16, e as u16);
                    }
                }
            }
        }
        let mut unit_head = BTreeMap::new();
        let mut unit_scale = BTreeMap::new();
        let mut unit_clip_scale = BTreeMap::new();
        if let Some(t) = db.table(2024) {
            for r in t.iter() {
                if let (Some(unit), Some(creo)) = (r.u16("UnitID"), r.u16("CreoID")) {
                    if let Some(scale) = creo_scale.get(&creo).copied().filter(|s| *s != 0) {
                        // Engine `0x007DA4B0`: the figure record's scale word (`+0x205`, written
                        // from the creature row's `Scaling` at creation, setter `0x006B6FD0`),
                        // clamped to [50, 200] percent, / 100. This alone scales the body: the
                        // draw (`CDrwFigureObject_vt14` 0x008AAF50) multiplies the base transform
                        // by it, and the per-slot walk (`0x007DB510` -> `0x007DADE0`) scales each
                        // slot's matrix by `body_reference / slot_reference` (the `fdivr` at
                        // `0x007DAF03`), so the body slot's own factor is 1 and a race's
                        // `equipmentscaling` normalises only cross-race equipment (see
                        // [`Attachment::item_scale`]). The old rule multiplied the whole figure by
                        // the race's `equipmentscaling`, which drew every creature whose body item
                        // carries a race - goblins (75), skeletons (85), zombies (80) - far too
                        // small, and trolls/dwarves (body items of race 0, creature races with a
                        // scaling) at the creature race's factor instead of 1.
                        let clamped = (scale.clamp(50, 200) as f32) / 100.0;
                        unit_scale.insert(unit, clamped);
                        unit_clip_scale.insert(unit, clamped);
                    }
                    if creo_female.contains(&creo) {
                        unit_female.insert(unit);
                    }
                    if let Some(head) = creo_head.get(&creo).copied().filter(|h| *h != 0) {
                        unit_head.insert(unit, head);
                    }
                }
            }
        }
        let mut landscape: BTreeMap<u16, Vec<String>> = BTreeMap::new();
        for key in vfs.keys() {
            let Some(rest) = key.strip_prefix("texture/landscape_island_") else {
                continue;
            };
            let Some(stem) = rest.strip_suffix(".dds") else {
                continue;
            };
            if let Some(n) = stem.get(..3).and_then(|n| n.parse::<u16>().ok()) {
                landscape.entry(n).or_default().push(key.to_string());
            }
        }
        let landscape = landscape
            .into_iter()
            .filter_map(|(n, names)| {
                // The base map is the one a `<stem>d` detail map sits beside.
                let base = names
                    .iter()
                    .find(|a| {
                        let detail = a.replace(".dds", "d.dds");
                        names.contains(&detail)
                    })
                    .or_else(|| names.iter().min_by_key(|a| a.len()))?;
                Some((n, base.clone()))
            })
            .collect();
        Ok(Art {
            vfs: std::sync::Arc::new(vfs),
            mods_root: None,
            items,
            heads,
            unit_items,
            unit_head,
            unit_female,
            unit_scale,
            unit_clip_scale,
            race_scale,
            landscape,
            stats: RefCell::new(TextureStats::default()),
            curated: RefCell::new(crate::curated::CuratedTextures::from_environment()),
            prefetch: RefCell::new(None),
            streaming: std::cell::Cell::new(false),
            verdicts: RefCell::new(std::sync::Arc::new(std::sync::Mutex::new(
                std::collections::HashMap::new(),
            ))),
            verdicts_job: RefCell::new(None),
            figures: std::sync::Arc::default(),
            object_library: std::sync::Arc::default(),
        })
    }

    // --- the read-ahead (PERF-01, perf-r44) -------------------------------------------------

    /// Read `names` ahead of the build, on a worker of its own: the curated folder's files and
    /// the install's own, on [`crate::texture_source::threads_from_env`] threads, bounded by
    /// [`crate::texture_source::budget_from_env`]. A later [`Art::texture`] or
    /// [`Art::texture_at`] for one of them takes the bytes from here (waiting for a read that is
    /// in flight, reading the file itself when no reader reached it yet) instead of the disk.
    ///
    /// The names are the ones the build will ask for (a texture's file name, `.dds`/`.tga`
    /// included); a name that is not listed, or whose slot the build already took, is read the
    /// old way. A new read-ahead cancels the previous one (its untaken bytes are dropped).
    /// `OPENFORCE_NO_TEXTURE_PREFETCH` turns the read-ahead off.
    pub fn prefetch_textures(&self, names: Vec<String>) {
        self.read_ahead(names, crate::texture_source::budget_from_env());
    }

    /// [`Art::prefetch_textures`] for names the game may ask for much later (a figure a script
    /// spawns mid-map): the look-ahead is capped at [`ASYNC_READ_AHEAD_BUDGET`] so the bytes it
    /// keeps are small.
    pub fn prefetch_textures_async(&self, names: Vec<String>) {
        let budget = crate::texture_source::budget_from_env().min(ASYNC_READ_AHEAD_BUDGET);
        self.read_ahead(names, budget);
    }

    /// A copy for another thread's own lookups (placestutter20: the portrait thread). The
    /// read-ahead handles stay with this art, so dropping the copy cancels nothing
    /// ([`Art`]'s drop cancels the read-ahead it holds) and the copy takes none of the bytes
    /// read ahead for the game.
    pub fn detached(&self) -> Art {
        let copy = self.clone();
        let _ = copy.prefetch.borrow_mut().take();
        let _ = copy.verdicts_job.borrow_mut().take();
        let _ = copy.take_texture_stats();
        copy
    }

    /// Cancel the running read-ahead and drop the bytes it holds (the end of a build).
    pub fn end_read_ahead(&self) {
        if let Some(old) = self.prefetch.borrow_mut().take() {
            old.cancel();
        }
        // The verdicts' readers hold copies of this art and read files: the build waits for them
        // (it asked for every name by now, so they are at their last file). A reader that is slow
        // cannot hang the load: the wait is bounded, and the build decodes what is missing.
        if let Some(job) = self.verdicts_job.borrow_mut().take() {
            job.wait(std::time::Duration::from_secs(20));
            // The readers decoded their files on their own art clones; their totals belong to
            // this build's texture line (perf-r47).
            let readers = job.take_stats();
            self.update_stats(|stats| stats.add(&readers));
        }
    }

    // --- the verdicts' read-ahead (perf-r47) ------------------------------------------------

    /// Read the texel-only verdicts of `names` ahead of the build, on threads of their own
    /// (perf-r47): a streaming build asks for one per texture inside its loops and each needs the
    /// file's texels decoded (2.6 s of Greyfell's objects stage). The verdicts are a pure
    /// function of the file, so they are the same whichever thread computes them; the table is
    /// shared with this art's clones, and each reader holds a clone of its own (the art's tables
    /// are not shared between threads).
    pub fn prefetch_verdicts(&self, names: Vec<String>) {
        if names.is_empty()
            || std::env::var_os(crate::texture_source::DISABLE_ENV).is_some()
            || std::env::var_os("OPENFORCE_NO_VERDICT_AHEAD").is_some()
        {
            return;
        }
        let mut names = names;
        names.sort();
        names.dedup();
        // A previous batch finishes first (its table is about to be replaced); its decode totals
        // still belong to the build (perf-r47).
        if let Some(previous) = self.verdicts_job.borrow_mut().take() {
            previous.wait(std::time::Duration::from_secs(20));
            let readers = previous.take_stats();
            self.update_stats(|stats| stats.add(&readers));
        }
        let table = std::sync::Arc::new(std::sync::Mutex::new(std::collections::HashMap::new()));
        *self.verdicts.borrow_mut() = std::sync::Arc::clone(&table);
        let threads = crate::live::scene_build_threads().min(names.len());
        let job = std::sync::Arc::new(VerdictJob::default());
        *self.verdicts_job.borrow_mut() = Some(std::sync::Arc::clone(&job));
        let names = std::sync::Arc::new(names);
        let arts: Vec<Art> = (0..threads)
            .map(|_| {
                // A reader counts only its own decodes: a clone copies this art's totals, and the
                // build already takes them (perf-r47).
                let art = self.clone();
                let _ = art.take_texture_stats();
                art
            })
            .collect();
        let spawned = std::thread::Builder::new()
            .name("verdicts".into())
            .spawn(move || {
                // Marked done even if a reader panics (a reader's panic must not hang the build).
                struct DoneOnDrop(std::sync::Arc<VerdictJob>);
                impl Drop for DoneOnDrop {
                    fn drop(&mut self) {
                        self.0
                            .done
                            .store(true, std::sync::atomic::Ordering::Release);
                    }
                }
                let _done = DoneOnDrop(std::sync::Arc::clone(&job));
                let count = names.len();
                let chunk = count.div_ceil(threads.max(1));
                std::thread::scope(|scope| {
                    for (n, art) in arts.into_iter().enumerate() {
                        let names = std::sync::Arc::clone(&names);
                        let table = std::sync::Arc::clone(&table);
                        let job = std::sync::Arc::clone(&job);
                        scope.spawn(move || {
                            let from = (n * chunk).min(count);
                            let to = (from + chunk).min(count);
                            for name in names.get(from..to).unwrap_or(&[]) {
                                let found = art.verdicts_of_file(name);
                                if let Ok(mut map) = table.lock() {
                                    map.insert(name.clone(), found);
                                }
                            }
                            // This reader's decodes, for the build's texture line (perf-r47).
                            let mine = art.take_texture_stats();
                            if let Ok(mut total) = job.stats.lock() {
                                total.add(&mine);
                            }
                        });
                    }
                });
            });
        if spawned.is_err() {
            // No thread: the build decodes them itself, as before.
            *self.verdicts_job.borrow_mut() = None;
        }
    }

    /// The verdicts a reader stored for `name`, taken once. `Some(None)`: the file has none (do
    /// not read it again); `None`: the readers have not reached it, the caller decodes.
    fn take_prefetched_verdicts(&self, name: &str) -> Option<Option<crate::scene::TexelVerdicts>> {
        let table = std::sync::Arc::clone(&self.verdicts.borrow());
        let mut map = table.lock().ok()?;
        map.remove(name)
    }

    /// The texel-only verdicts of a texture's file, read and decoded here (a reader's own work,
    /// perf-r47). The files are the build's own order: the curated copy first, then the install's.
    fn verdicts_of_file(&self, name: &str) -> Option<crate::scene::TexelVerdicts> {
        // A curated file that carries its verdicts answers from its header (PERF-01-109).
        if !name.contains(['/', '\\']) {
            let curated = self.curated.borrow();
            if let Some((_, source)) = curated.path_of(name) {
                if let Some(key) = curated.shape_key(name, false).and_then(|f| f.verdicts) {
                    if source == crate::curated::Source::Hd {
                        crate::curated::CuratedTextures::count_hd();
                    } else {
                        crate::curated::CuratedTextures::count_converted();
                    }
                    drop(curated);
                    return Some(self.copy_verdicts(name, key_verdicts(key)));
                }
            }
        }
        let bytes = self.file_bytes(name)?;
        if bytes.is_empty() {
            return None;
        }
        self.decoded_verdicts(name, &bytes)
    }

    /// A texture's file bytes, curated first then shipped, without the byte read-ahead (a reader
    /// must not take the bytes the build waits for). The HD counter moves as the build's own read
    /// moved it, so the load's report does not change.
    fn file_bytes(&self, name: &str) -> Option<Vec<u8>> {
        // A mod's own file first (MOD-02-56): the base game's curated copy is not the picture.
        if let Some(bytes) = self.mod_texture_bytes(name) {
            return Some(bytes);
        }
        if !name.contains(['/', '\\']) {
            let curated = self.curated.borrow();
            if let Some((path, source)) = curated.path_of(name) {
                if let Ok(bytes) = curated.read_file(&path) {
                    if crate::curated::blocks_of(&bytes).is_ok() {
                        if source == crate::curated::Source::Hd {
                            crate::curated::CuratedTextures::count_hd();
                        } else {
                            crate::curated::CuratedTextures::count_converted();
                        }
                        return Some(bytes);
                    }
                }
            }
        }
        let answer = SourceLookup {
            curated: &self.curated.borrow(),
            vfs: &self.vfs,
        }
        .bytes(name);
        match answer {
            Ok(crate::texture_source::Fetched::Raw(bytes)) => return Some(bytes),
            Ok(crate::texture_source::Fetched::Blocks(blocks)) => {
                return sf_image::blocks_to_ktx2(&blocks, 3).ok()
            }
            Err(_) => {}
        }
        for ext in TEXTURE_EXTENSIONS {
            if let Some(bytes) = self.read(&format!("texture/{name}.{ext}")) {
                return Some(bytes);
            }
        }
        None
    }

    fn read_ahead(&self, names: Vec<String>, budget: usize) {
        if std::env::var_os(crate::texture_source::DISABLE_ENV).is_some()
            || names.is_empty()
            || self.streaming.get()
        {
            // A streaming build takes no texture bytes of its own: the read-ahead would only
            // fill RAM with copies the build drops again (PERF-01-RAM).
            return;
        }
        let table = crate::texture_source::Prefetched::new(names, budget);
        if table.is_empty() {
            return;
        }
        let shared = std::sync::Arc::new(table);
        // The table is installed before the readers start, so the build's first load already
        // finds its slot (and waits for, or claims, it).
        if let Some(old) = self
            .prefetch
            .borrow_mut()
            .replace(std::sync::Arc::clone(&shared))
        {
            old.cancel();
        }
        // The worker owns what it reads from: a snapshot of the curated listings and a share of
        // the file system. It ends when every slot is read or claimed, or the table is cancelled.
        let curated = self.curated.borrow().clone();
        let vfs = std::sync::Arc::clone(&self.vfs);
        let spawned = std::thread::Builder::new()
            .name("texture-read-ahead".into())
            .spawn(move || {
                let source = SourceLookup {
                    curated: &curated,
                    vfs: &vfs,
                };
                shared.fill(crate::texture_source::threads_from_env(), |name| {
                    source.bytes(name)
                });
            });
        if spawned.is_err() {
            // No thread: the build reads everything itself, as before.
            self.end_read_ahead();
        }
    }

    /// This art with the mods folder named, so a mod's own texture file wins over the curated
    /// copy of the base game (a mod is a later mount than the base the folder converts).
    #[must_use]
    pub fn with_mods_root(mut self, root: Option<PathBuf>) -> Art {
        self.mods_root = root;
        self
    }

    /// The bytes of a texture the run's **mods** carry, in the probe order, when the mount that
    /// serves it is under `<mods root>\mods`: a mod replaces the game's file, so its raw copy is
    /// the picture - not the curated conversion of the base game's (MOD-02-42, MOD-02-56).
    fn mod_texture_bytes(&self, stem: &str) -> Option<Vec<u8>> {
        let mods_dir = self.mods_root.as_deref()?.join("mods");
        for name in texture_probe_names(stem) {
            let path = format!("texture/{name}");
            let key = sf_io::vfs::normalise(&path);
            let from_mod = self
                .vfs
                .serving_mount(&key)
                .is_some_and(|mount| mount.path().starts_with(&mods_dir));
            if !from_mod {
                continue;
            }
            if let Ok(bytes) = self.vfs.read_virtual(&key) {
                return Some(bytes);
            }
        }
        None
    }

    /// The bytes of a texture's file, from the curated folder first (as the GPU's blocks, so
    /// the read and the inflate are the ones the build would have paid) and then the install's
    /// own file through the virtual file system. This is the source a prefetch reads and the
    /// build's fallback uses, so both see the same bytes.
    pub fn source_bytes(&self, name: &str) -> crate::texture_source::Answer {
        // A streaming build's read-ahead is cancelled when it is turned on, but a script's
        // spawn read-ahead can start again later: its bytes are the file's too. A slot no
        // reader reached yet is skipped (the build's own read answers the file below).
        if let Some(answer) = self
            .prefetch
            .borrow()
            .as_ref()
            .and_then(|table| table.take_if_ready(name))
        {
            return answer;
        }
        // A mod's own file is the picture over the base game's curated copy (MOD-02-56).
        if let Some(bytes) = self.mod_texture_bytes(name) {
            return Ok(crate::texture_source::Fetched::Raw(bytes));
        }
        // The curated folder first, as the build's own lookup reads it (PERF-01-RAM): a streamed
        // texture's shape came from the curated copy, so its bytes must too.
        if !name.contains(['/', '\\']) {
            let curated = self.curated.borrow();
            if let Some((path, source)) = curated.path_of(name) {
                if let Ok(bytes) = curated.read_file(&path) {
                    if crate::curated::blocks_of(&bytes).is_ok() {
                        if source == crate::curated::Source::Hd {
                            crate::curated::CuratedTextures::count_hd();
                        } else {
                            crate::curated::CuratedTextures::count_converted();
                        }
                        return Ok(crate::texture_source::Fetched::Raw(bytes));
                    }
                }
            }
        }
        let answer = SourceLookup {
            curated: &self.curated.borrow(),
            vfs: &self.vfs,
        }
        .bytes(name);
        if matches!(answer, Ok(crate::texture_source::Fetched::Raw(_))) {
            return answer;
        }
        // The install's own file: the name may be a stem (the terrain tiles' `_l8` names, a
        // texture the curated folder lacks), so the build's own probe order answers it.
        for ext in TEXTURE_EXTENSIONS {
            if let Some(bytes) = self.read(&format!("texture/{name}.{ext}")) {
                return Ok(crate::texture_source::Fetched::Raw(bytes));
            }
        }
        answer
    }

    /// The bytes of `name` from the read-ahead, when it holds them.
    fn prefetched_bytes(&self, name: &str) -> Option<crate::texture_source::Answer> {
        if self.streaming.get() {
            // A streaming build keeps no texture bytes of its own (PERF-01-RAM): the read-ahead
            // would only fill RAM with copies the build drops again straight away.
            return None;
        }
        let table = self.prefetch.borrow();
        table.as_ref()?.take(name)
    }

    /// Turn the streaming load on or off (PERF-01-RAM): while it is on, [`Art::texture`] and
    /// [`Art::texture_at`] answer with a texture that holds **no pixels** - its name, size and
    /// format - and the renderer uploads it from the file when the scene is built
    /// ([`crate::gpu::GpuRenderer::upload_released`]). The read-ahead is off while it is on.
    ///
    /// The rules that read texels at build time do not see them here; a caller that needs them
    /// ([`crate::black_sheet`]'s verdicts) reads the file again for the textures it asks about.
    pub fn set_streaming(&self, on: bool) {
        self.streaming.set(on);
        if on {
            self.end_read_ahead();
        }
    }

    /// [`Art::set_streaming`] that leaves a running read-ahead alone, for a caller that cannot
    /// hand its work to [`Art::streamed_for`].
    pub fn stream_shapes(&self, on: bool) {
        self.streaming.set(on);
    }

    /// Run `work` with textures answered as shapes ([`Art::set_streaming`]) and the mode as it
    /// was afterwards, for a part of a load or a worker whose textures the renderer reads from
    /// their files anyway (PERF-01-110). Unlike [`Art::set_streaming`] it leaves a
    /// running read-ahead alone.
    pub fn streamed_for<T>(&self, work: impl FnOnce() -> T) -> T {
        let before = self.streaming.replace(true);
        let out = work();
        self.streaming.set(before);
        out
    }

    /// Whether the streaming load is on ([`Art::set_streaming`]).
    pub fn streaming(&self) -> bool {
        self.streaming.get()
    }

    /// The texture `TextureData::streamed` describes for `name`, when the streaming load is on:
    /// the file's size and format, no pixels.
    fn streamed(&self, name: &str) -> Option<TextureData> {
        if !self.streaming.get() || name.contains(['/', '\\']) {
            return None;
        }
        let known = || {
            self.figures
                .lock()
                .ok()
                .and_then(|cache| cache.shapes.get(name).cloned())
        };
        if let Some(known) = known() {
            return known;
        }
        let one = self.loading_lock(name);
        let _one = one.as_ref().and_then(|lock| lock.lock().ok());
        if let Some(known) = known() {
            return known;
        }
        let found = self.probe_streamed(name);
        if let Ok(mut cache) = self.figures.lock() {
            cache.shapes.insert(name.to_string(), found.clone());
        }
        found
    }

    /// The lock one load of the texture `name` holds ([`FigureCache::loading`]).
    fn loading_lock(&self, name: &str) -> Option<std::sync::Arc<std::sync::Mutex<()>>> {
        let mut cache = self.figures.lock().ok()?;
        Some(std::sync::Arc::clone(
            cache.loading.entry(name.to_string()).or_default(),
        ))
    }

    /// [`Art::streamed`] read from the files.
    fn probe_streamed(&self, name: &str) -> Option<TextureData> {
        // A mod's own file is the picture the upload reads ([`Art::source_bytes`], MOD-02-56):
        // the shape, alpha class and verdicts come from it too, not from the base game's
        // curated copy of the name (blackrect152).
        if let Some(bytes) = self.mod_texture_bytes(name) {
            if let Ok((format, width, height)) = sf_image::probe_shape(&bytes) {
                if let Some(texture) =
                    self.streamed_with_texels(name, width, height, format, &bytes)
                {
                    return Some(texture);
                }
            }
        }
        // The alpha class the file declares is the texture's verdict (PERF-01-RAM): a converted
        // or HD KTX2 carries it in its key/value data, so the streamed texture needs no texels
        // to answer the material, walk and black-sheet rules.
        let curated = self.curated.borrow();
        // The HD copy first while the setting is on, else the converted one.
        let hd = curated
            .hd_on()
            .then(|| curated.shape_key(name, true))
            .flatten();
        let found = hd.or_else(|| curated.shape_key(name, false));
        drop(curated);
        if let Some(file) = found {
            let mut texture = TextureData::streamed_with_alpha(
                name,
                file.width,
                file.height,
                file.format,
                file.alpha.coverage(),
            );
            if let Some(texture) = texture.as_mut() {
                match file.verdicts {
                    // The key came with the shape: no second read ([`Art::streamed_verdicts`]).
                    Some(key) => {
                        self.take_prefetched_verdicts(name);
                        texture.verdicts = Some(self.copy_verdicts(name, key_verdicts(key)));
                    }
                    None => self.streamed_verdicts(texture),
                }
            }
            return texture;
        }
        let path = format!("texture/{name}");
        let bytes = self.read(&path)?;
        let (format, width, height) = sf_image::probe_shape(&bytes).ok()?;
        self.streamed_with_texels(name, width, height, format, &bytes)
    }

    /// The streamed texture of a curated file whose blocks are in hand: its shape and the alpha
    /// class the file declares, then the texel-only verdicts ([`Art::streamed_verdicts`]).
    fn streamed_from_blocks(
        &self,
        name: &str,
        blocks: sf_image::BlockImage,
    ) -> Option<TextureData> {
        let mut texture = TextureData::streamed_with_alpha(
            name,
            blocks.width,
            blocks.height,
            blocks.format,
            blocks.alpha,
        )?;
        self.streamed_verdicts(&mut texture);
        Some(texture)
    }

    /// The streamed texture of a shipped file: its shape, then the texel-only verdicts, which
    /// need the texels: the file is decoded once here and dropped at once (PERF-01-RAM).
    fn streamed_with_texels(
        &self,
        name: &str,
        width: u32,
        height: u32,
        format: sf_image::PixelFormat,
        bytes: &[u8],
    ) -> Option<TextureData> {
        let mut texture = TextureData::streamed(name, width, height, format)?;
        texture.verdicts = self.decoded_verdicts(name, bytes);
        Some(texture)
    }

    /// The texel-only verdicts of a streamed texture (PERF-01-RAM): every streamed constructor
    /// calls this, so no branch can miss them. A file that carries them as a key is read without
    /// a decode; otherwise the verdicts are read ahead (perf-r47, [`Art::prefetch_verdicts`]) or
    /// the file is decoded here once, the verdicts taken, the texels dropped.
    fn streamed_verdicts(&self, texture: &mut TextureData) {
        if texture
            .verdicts
            .is_some_and(|v| v.black_sheet || v.ground_decal)
        {
            return;
        }
        if let Some(found) = self.take_prefetched_verdicts(&texture.name) {
            if found.is_some() {
                texture.verdicts = found;
            }
            return;
        }
        // The file the texture's shape came from is the curated copy first, then the shipped
        // file (the build's own order): its texels give the verdicts.
        let bytes = match self.source_bytes(&texture.name) {
            Ok(crate::texture_source::Fetched::Raw(bytes)) => bytes,
            Ok(crate::texture_source::Fetched::Blocks(blocks)) => {
                sf_image::blocks_to_ktx2(&blocks, 3)
                    .ok()
                    .unwrap_or_default()
            }
            Err(_) => return,
        };
        if bytes.is_empty() {
            return;
        }
        let started = Instant::now();
        let found = self.decoded_verdicts(&texture.name, &bytes);
        verdict_clock(started.elapsed().as_nanos() as u64);
        if let Some(verdicts) = found {
            texture.verdicts = Some(verdicts);
        }
    }

    /// Give a texture the verdicts its curated file carries as a key, so a texture added to a
    /// running scene is never scanned for them (a figure's 2048² BC7 skin costs 300 ms of
    /// software decode, which stalled the render thread on every new figure: PERF-01-SCENE-61).
    /// Only in the non-streaming load; a file without the key keeps `None`.
    fn attach_key_verdicts(&self, data: &mut TextureData) {
        if self.streaming.get() || data.verdicts.is_some() {
            return;
        }
        if let Ok(crate::texture_source::Fetched::Raw(bytes)) = self.source_bytes(&data.name) {
            if let Some(v) = sf_image::ktx2::verdicts_of(&bytes) {
                data.verdicts = Some(self.copy_verdicts(&data.name, key_verdicts(v)));
            }
        }
    }

    /// The verdicts of a texture's file, decoded once and dropped: the file's `OFVerdicts` key
    /// when the converter wrote it, else the texels' own scan.
    fn decoded_verdicts(&self, name: &str, bytes: &[u8]) -> Option<crate::scene::TexelVerdicts> {
        if let Some(verdicts) = sf_image::ktx2::verdicts_of(bytes) {
            return Some(self.copy_verdicts(name, key_verdicts(verdicts)));
        }
        let data = self.texture_from_bytes(name, bytes)?;
        if data.pixels_released() {
            return None;
        }
        let verdicts = crate::scene::TexelVerdicts::from_texels(&data);
        Some(self.copy_verdicts(name, verdicts))
    }

    /// The verdicts a copy of `name` is drawn with: the copy's own, and a black sheet
    /// (RENDER-01-07) when the shipped picture it was made from is one (ASSETS-02-6). An
    /// HD copy of such a sheet has a 1-bit mask with black under its holes (the converter's
    /// rule), and its BC7 noise can read below the sheet rule's share of black: drawn
    /// alpha-tested it paints every faint black texel solid (the black sprigs).
    fn copy_verdicts(
        &self,
        name: &str,
        mut verdicts: crate::scene::TexelVerdicts,
    ) -> crate::scene::TexelVerdicts {
        if !verdicts.black_sheet && !verdicts.fully_opaque && self.copy_of_black_sheet(name) {
            verdicts.black_sheet = true;
        }
        verdicts
    }

    /// Whether `name` is served by an HD copy whose shipped picture is a black sheet: the
    /// converted copy's verdict (the shipped picture at its own size), or the install's own file
    /// when there is no converted tier.
    fn copy_of_black_sheet(&self, name: &str) -> bool {
        if name.contains(['/', '\\']) {
            return false;
        }
        let converted = {
            let curated = self.curated.borrow();
            if !curated.has_hd(name) {
                return false;
            }
            curated.converted_black_sheet(name)
        };
        converted.unwrap_or_else(|| self.shipped_black_sheet(name))
    }

    /// The black-sheet rule on the install's own `texture/<name>`.
    fn shipped_black_sheet(&self, name: &str) -> bool {
        let stem = sf_assets::curated_textures::texture_stem(name);
        ["dds", "tga"]
            .iter()
            .find_map(|ext| self.read(&format!("texture/{stem}.{ext}")))
            .and_then(|bytes| sf_image::decode(&bytes).ok())
            .is_some_and(|d| {
                crate::black_sheet::is_black_sheet_texels(
                    &d.pixels,
                    d.width as usize,
                    d.height as usize,
                )
            })
    }

    pub fn exists(&self, path: &str) -> bool {
        self.vfs.resolve(path).is_some()
    }

    /// Whether `stem` is a head mesh the data names (`script/sql_head.lua`, male or female).
    pub fn is_head_mesh(&self, stem: &str) -> bool {
        self.heads.values().any(|(male, female)| {
            male.eq_ignore_ascii_case(stem) || female.eq_ignore_ascii_case(stem)
        })
    }

    pub fn read(&self, path: &str) -> Option<Vec<u8>> {
        self.vfs.read_virtual(path).ok()
    }

    /// The `sql_item` mesh of an item (`meshmalecold`/`meshfemalecold`), `None` when the item
    /// has no figure mesh. The material rule reads it for the mesh-name label (RENDER-01-24).
    pub fn item_mesh(&self, item: u16, female: bool) -> Option<&str> {
        self.items.get(&item).map(|a| a.mesh(female))
    }

    /// The item's chunk-2015 `WeaponMaterial` foreign key, 0 when it has no weapon row.
    pub fn item_weapon_material(&self, item: u16) -> u16 {
        self.items.get(&item).map_or(0, |a| a.weapon_material)
    }

    /// The pairs of a table a shipped Lua script returns (`script/sql_object.lua` ...).
    pub(crate) fn script_table(&self, name: &str) -> R<Vec<(sf_lua::Value, sf_lua::Value)>> {
        lua_table(&self.vfs, name)
    }

    /// The size factor of a unit's figure: the creature row's `Scaling`, clamped to [50,200]
    /// percent, / 100 (FIG-STAT-T4 rule 6: the engine's record scale `0x007DA4B0`; the race's
    /// `equipmentscaling` is not in it — the body's own reference cancels in the draw). The
    /// avatar and units without a row are 1.0.
    pub fn unit_scale(&self, unit_id: u16) -> f32 {
        self.unit_scale.get(&unit_id).copied().unwrap_or(1.0)
    }

    /// The factor the walk clock divides the drawn ground by (`0x007D9BD0` -> `0x007DA4B0`):
    /// the same record scale [`Art::unit_scale`] returns.
    pub fn unit_clip_scale(&self, unit_id: u16) -> f32 {
        self.unit_clip_scale.get(&unit_id).copied().unwrap_or(1.0)
    }

    /// The meshes and animation set of a unit, or `None` when it wears no figure mesh.
    pub fn recipe(&self, unit_id: u16) -> Option<Recipe> {
        let slots = self.unit_slots(unit_id);
        self.dress_slots(
            unit_id,
            self.unit_female.contains(&unit_id),
            unit_id == 0,
            &slots,
            Grip::default(),
            HeroLook::default(),
            0,
            false,
            false,
            // A recipe by unit has no owner: every body variant's player colour is 0 (`_cold`),
            // the body a preview and owner 0 draw.
            0,
        )
    }

    /// The `(slot, item)` rows a unit-table unit wears.
    fn unit_slots(&self, unit_id: u16) -> [u16; 16] {
        let mut slots = [0u16; 16];
        for (slot, item) in self.unit_items.get(&unit_id).into_iter().flatten() {
            if let Some(s) = slots.get_mut(usize::from(*slot)) {
                *s = *item;
            }
        }
        slots
    }

    /// The unit's dressed look as a posed model (the editor's thumbnails and Data preview,
    /// GAME-WINDOW): the unit-table rows' recipe ([`Self::recipe`]) loaded and scaled with the
    /// unit's record scale ([`Self::unit_scale`]) - the two calls a look needs, in one.
    /// `None` when the row wears no figure mesh or its model does not load.
    pub fn unit_look(&self, unit_id: u16) -> Option<crate::figure_model::FigureModel> {
        let recipe = self.recipe(unit_id)?;
        let model = crate::figure_model::FigureModel::load(self, &recipe).ok()?;
        Some(model.with_scale(self.unit_scale(unit_id)))
    }

    /// How a figure is dressed (FIG-STAT-T4): the body meshes by race and sex, the creation head
    /// for the hero, each worn item's mesh swapped in or hung on its bone, and the grip that
    /// picks the attack clip. The figure's own equipment slots are the truth; a unit-table unit
    /// whose record has none yet wears its `unit_equipment` rows. The body's owner colour is
    /// variant 0 (`_cold`, the body a preview, a creation screen and owner 0 draw); a live
    /// figure takes its owner's variant through [`Self::dress_colour`].
    pub fn dress(&self, figure: &sf_game::Figure, look: HeroLook) -> Option<Recipe> {
        self.dress_colour(figure, look, 0)
    }

    /// [`Self::dress`] with the owner's body variant ([`sf_game::World::body_colour`],
    /// RTS-01-133/139): it picks which of the four registered meshes an ordinary unit body
    /// wears (`_cold` 0, `_warm` 1, `_warm2` 2, `_cold2` 3).
    pub fn dress_colour(
        &self,
        figure: &sf_game::Figure,
        look: HeroLook,
        colour: u8,
    ) -> Option<Recipe> {
        let mut slots = figure.equipment;
        if slots.iter().all(|s| *s == 0) && figure.unit_id != 0 {
            slots = self.unit_slots(figure.unit_id);
        }
        let grip = Grip {
            weapon: figure.melee.kind,
            ranged: figure.ranged.kind,
            shield: slots
                .get(SLOT_LEFT)
                .and_then(|i| self.items.get(i))
                .is_some_and(ItemArt::is_shield),
        };
        // A figure without a unit is the avatar, unless it is a worker: the engine dresses
        // workers in their race's body item (chest slot, 0x006F83D0 / 0x006F84C1), so they are
        // drawn from their own slots like a unit.
        let worker = figure.unit_id == 0
            && slots.get(SLOT_CHEST).is_some_and(|i| *i != 0)
            && (sf_game::rts::is_civilian(figure.job.task)
                || sf_game::rts::construction::PRODUCER_KINDS.contains(&figure.job.task));
        // An avatar wears its **own** head and sex: the figure record's head word (+180, set at
        // creation by 0x006B6B30 from the creation choice, 0x006BA390) and its creation flag
        // (0x800). Every player's avatar carries them - the human's and a free game's computer
        // seats' alike - so `look` (the session's creation choice) is only the fallback for a
        // figure without a head word. Dressing every avatar with the human's look put a free
        // game's computer avatar on the human's sex: a male template's whole-body kit
        // (`FakeChest MPAvatar ...`) on the female rig stood in the bind pose (freegame-r68).
        let look = if figure.unit_id == 0 && !worker && figure.head != 0 {
            HeroLook {
                head: figure.head,
                female: figure.has_flag(sf_game::figure::figure_flags::FEMALE),
            }
        } else {
            look
        };
        // The figure's own creation flag first (0x800, 0x006F6082: every unit the engine makes
        // from a creature row carries it, and the hero summons and the avatar included), the
        // creature-row set as the fallback for a figure that has none.
        self.dress_slots(
            figure.unit_id,
            figure.has_flag(sf_game::figure::figure_flags::FEMALE)
                || self.unit_female.contains(&figure.unit_id),
            figure.unit_id == 0 && !worker,
            &slots,
            grip,
            look,
            figure.race,
            sf_game::rts::is_civilian(figure.job.task),
            figure.good != 0,
            colour,
        )
    }

    #[allow(clippy::too_many_arguments)]
    fn dress_slots(
        &self,
        unit_id: u16,
        figure_female: bool,
        avatar: bool,
        slots: &[u16; 16],
        grip: Grip,
        look: HeroLook,
        race: u8,
        carries: bool,
        carrying: bool,
        colour: u8,
    ) -> Option<Recipe> {
        // The avatar's sex is its creation choice; a unit's is the figure's creation FEMALE flag
        // (2005 `Flags` bit 0 through 0x006F6082), which used to be ignored: every NPC fell back
        // to the male meshes.
        let female = if avatar { look.female } else { figure_female };
        let worn = |slot: usize| slots.get(slot).and_then(|i| self.items.get(i));
        let mut meshes: Vec<String> = Vec::new();
        let mut animset = String::new();
        let mut attachments: Vec<Attachment> = Vec::new();
        for (slot, item) in slots.iter().enumerate().filter(|(_, i)| **i != 0) {
            let Some(art) = self.items.get(item) else {
                continue;
            };
            let mesh = art.mesh(female);
            // The chest item's mesh is the figure's body, and the one item the owner's colour
            // picks a file for (RTS-01-139): `object_figure_init.lua` registers every
            // category-1, sub-category-13 body under the four variants, one per owner colour.
            let coloured = (slot == SLOT_CHEST && art.subcat == SUB_FIGURE_BODY)
                .then(|| self.body_mesh(mesh, colour))
                .flatten();
            let mesh = coloured.as_deref().unwrap_or(mesh);
            // The body item of a unit that is meant to be unseen (the crossbow tower's garrison
            // shooter, unit 833: item 2323) names the engine's own placeholder mesh, one fully
            // transparent triangle. It is a body like any other, so the figure is drawn with it
            // (nothing shows) instead of falling back to the owner-coloured marker box.
            if mesh.starts_with("figure_") || mesh == INVISIBLE_BODY_MESH {
                if !meshes.iter().any(|m| m == mesh) {
                    meshes.push(mesh.to_string());
                }
                if animset.is_empty() {
                    // The library gives every hero-rig mesh the hero movies, whatever the row says.
                    animset = if mesh.starts_with("figure_hero") {
                        "figure_hero_male".to_string()
                    } else {
                        art.animset.clone()
                    };
                }
            } else if mesh.starts_with("equipment_") {
                // A carried good takes the right-hand weapon slot and clears the left-hand one
                // (`the slot builder 0x007DC750`: slot 1 = the good, slot 3 = 0), so neither hand item is
                // drawn while the worker carries something home (RENDER-01-20).
                if carrying && (slot == SLOT_RIGHT || slot == SLOT_LEFT) {
                    continue;
                }
                let mount = match slot {
                    SLOT_HEAD => Some(Mount::Head),
                    SLOT_RIGHT => Some(Mount::RightHand),
                    SLOT_LEFT if art.is_shield() => Some(Mount::LeftForearm),
                    SLOT_LEFT => Some(Mount::LeftHand),
                    _ => None,
                };
                if let Some(mount) = mount {
                    attachments.push(Attachment {
                        mesh: mesh.to_string(),
                        mount,
                        item: *item,
                        weapon_material: art.weapon_material,
                        // The item's own registered reference (`object_equipment_init.lua`
                        // registers every `equipment_*` mesh with its race's
                        // `equipmentscaling`; race 0 skips the call): the divisor of the
                        // body's (`0x007DADE0`, the `fdivr` at `0x007DAF03`).
                        item_scale: self.registered_scale(art.race),
                    });
                }
            }
        }
        // A whole-figure body in the chest slot (a boss such as Rohen: category 1, any
        // sub-category but chest 2 and robe 10) registers no `additionalskins`, so the library
        // draws it alone: no naked legs, no head (FIG-STAT-T4 rule 2; the extra head used to
        // overlap the body's own face).
        // The avatar is no exception: the draw key of every figure reads the chest slot
        // (`0x007E0AA0` case 1, FIG-STAT-T4 rule 8d), and the equip command keeps such a body out
        // of a player's chest slot (`0x0062AB90`), so only a script can put one there.
        let standalone = worn(SLOT_CHEST).is_some_and(|a| {
            a.category == 1
                && a.mesh(female).starts_with(FIGURE_MESH_PREFIX)
                && !matches!(a.subcat, SUB_CHEST | SUB_ROBE)
        });
        let hero_like = (avatar || animset.starts_with("figure_hero")) && !standalone;
        // The library object the chest item names (0x007E0AA0 keys it by the chest slot,
        // 0x006B26A0): `object_figure_init.lua` registers a hero chest (2) and a robe (10) with
        // `additionalskins`, and the empty chest's naked default (id 0) too.
        let additional_skins = match worn(SLOT_CHEST) {
            Some(a) => a.category == 1 && matches!(a.subcat, SUB_CHEST | SUB_ROBE),
            None => hero_like && slots.get(SLOT_CHEST).is_none_or(|i| *i == 0),
        };
        if hero_like {
            // A hero body is assembled from parts that share one rig (the library's
            // `additionalskins`: a chest item adds head and legs, a robe adds the head only, any
            // other hero-rig body piece stands alone).
            let sex = if female { "female" } else { "male" };
            let naked = |part: &str| format!("figure_hero_{sex}_{part}_naked");
            let chest = worn(SLOT_CHEST).filter(|a| a.mesh(female).starts_with("figure_hero"));
            let covers_legs = chest.is_some_and(|a| a.subcat != SUB_CHEST);
            let legs = worn(SLOT_LEGS).filter(|a| a.subcat == SUB_LEGS);
            // The hero's own slots define chest and legs; other hero-rig pieces stay.
            meshes.retain(|m| {
                !m.contains("_chest_") && !m.contains("_robe_") && !m.contains("_legs_")
            });
            if let Some(a) = chest {
                meshes.insert(0, a.mesh(female).to_string());
            } else if worn(SLOT_CHEST).is_none() || avatar {
                meshes.insert(0, naked("chest"));
            }
            if let Some(legs) = legs {
                meshes.push(legs.mesh(female).to_string());
            } else if !covers_legs {
                meshes.push(naked("legs"));
            }
            animset = format!("figure_hero_{}", if female { "female" } else { "male" });
            if female && !self.exists(&format!("animation/{animset}_idle.bob")) {
                animset = "figure_hero_male".into();
            }
        } else if standalone {
            // Drawn alone.
        } else if let Some(chest) = meshes.iter().find(|m| m.contains("_chest_")).cloned() {
            if !meshes.iter().any(|m| m.contains("_legs_")) {
                let legs = chest
                    .split("_chest_")
                    .next()
                    .map(|p| format!("{p}_legs_naked"));
                meshes.extend(legs);
            }
        }
        if hero_like {
            let head = if avatar {
                // Head 0 is "none" (chunk 2049 holds 1..32; r64 removed the `.max(1)` clamps so
                // the data carries the truth), but a hero is never drawn headless: the draw falls
                // back to the creation screen's first head (ours, lead review r64).
                Some(if look.head == 0 { 1 } else { look.head })
            } else {
                self.unit_head.get(&unit_id).copied()
            };
            if let Some((male, fem)) = head.and_then(|h| self.heads.get(&h)) {
                let mesh = if female && !fem.is_empty() { fem } else { male };
                if !mesh.is_empty() {
                    meshes.push(mesh.clone());
                }
            }
        }
        // Every other mesh (a hero's body, a robe, the head) is named whole by its item row; the
        // body's variant was resolved above. A name with no file is left out.
        let meshes: Vec<String> = meshes.into_iter().filter(|m| self.mesh_exists(m)).collect();
        attachments.retain(|a| self.exists(&format!("mesh/{}.msb", a.mesh)));
        let carry = if carries {
            self.carry_art(race)
        } else {
            Vec::new()
        };
        // The figure library's select size for the body mesh the engine registers the figure
        // object from (`GetShadowSize(t.mesh.male)`, `object_figure_init.lua`) - always the
        // **male** mesh, which the library keeps for every variant of the item. No chest item:
        // the library's id-0 naked hero chest is the body object. A hero (the avatar and every
        // rune hero) takes `hero` 1.0, a titan `_titan_` 2.0 (FIG-STAT-T9).
        let body_mesh = worn(SLOT_CHEST)
            .filter(|a| a.mesh(female).starts_with(FIGURE_MESH_PREFIX))
            .map(|a| a.mesh(false).to_string())
            .or_else(|| {
                (hero_like && slots.get(SLOT_CHEST).is_none_or(|i| *i == 0)).then(|| {
                    format!(
                        "figure_hero_{}_chest_naked",
                        if female { "female" } else { "male" }
                    )
                })
            });
        let select_size = (body_mesh.map_or(FIGURE_SHADOW_DEFAULT, |mesh| {
            crate::objects::figure_shadow_size(&mesh)
        }) * 100.0)
            .round() as u16;
        (!meshes.is_empty()).then_some(Recipe {
            meshes,
            animset,
            attachments,
            carry,
            grip,
            // The body item's registered reference (the chest slot's figure mesh, else the
            // first figure mesh's item): the numerator of the attachments'
            // [`Attachment::item_scale`] factor (`0x007DB542` reads it off the figure's body
            // object). The body slot's own factor is `body/body` = 1, so the body itself
            // always draws at the record scale.
            body_scale: worn(SLOT_CHEST)
                .filter(|a| a.mesh(female).starts_with("figure_"))
                .or_else(|| {
                    slots.iter().filter(|i| **i != 0).find_map(|i| {
                        self.items
                            .get(i)
                            .filter(|a| a.mesh(female).starts_with("figure_"))
                    })
                })
                .map_or(100, |a| self.registered_scale(a.race)),
            select_size,
            additional_skins,
        })
    }

    /// Whether the install ships the figure mesh `m` (`skinning/b20` or `mesh`).
    fn mesh_exists(&self, m: &str) -> bool {
        mesh_ships(&self.vfs, m)
    }

    /// The file a body item draws for an owner colour (RTS-01-139): the item's row names the
    /// bare stem (`figure_human_worker`), and `object_figure_init.lua` registers the four
    /// variants `<stem>_cold` (0), `<stem>_warm` (1), `<stem>_warm2` (2) and `<stem>_cold2` (3)
    /// for every category-1, sub-category-13 body. The library's masked lookup answers variant 0
    /// when a variant has no entry, so a miss falls back to `_cold`; the bare stem itself is
    /// tried last for a row that already names a file. `None` when none of them exists.
    fn body_mesh(&self, stem: &str, colour: u8) -> Option<String> {
        let suffix = crate::figure_colour::suffix(colour);
        let named = format!("{stem}{suffix}");
        if self.mesh_exists(&named) {
            return Some(named);
        }
        let cold = format!("{stem}_cold");
        if colour != 0 && self.mesh_exists(&cold) {
            return Some(cold);
        }
        self.mesh_exists(stem).then(|| stem.to_string())
    }

    /// The reference scale an item of `race` registers its mesh with, in percent
    /// (`SetReferenceScale(sql_races[race].equipmentscaling * 0.01)`,
    /// `object_figure_init.lua` line 254 / `object_equipment_init.lua` line 15; the default of
    /// a race-0 item — the call is skipped — is the ctor's 1.0, `CDrwObject_ctor 0x0086F940`
    /// writing `+0x24`). 100 when the race is unknown.
    fn registered_scale(&self, race: u16) -> u16 {
        (race != 0)
            .then(|| self.race_scale.get(&race).copied())
            .flatten()
            .unwrap_or(100)
    }

    /// The goods a worker of `race` can carry home (`RegisterGood`: the equipment library id
    /// `8192 + 64 * race + good`), with the mesh the install ships for that race. **The mount is
    /// the engine's** (M-A L4 vis-l7): the good is put in the figure's slot 1, `R Hand weapon`
    /// (`the slot builder 0x007DC750` writes the item id `8192 + 64*race + good` there and zeroes slot 3, and
    /// `Eng_Figure_EquipmentSlotNames` binds slot 1 to `"R Hand weapon"`), and the good meshes are
    /// authored around that bone (the log's box is 1.7 units along the bone through the origin,
    /// the net 2.55). The walk's carry movie (`carry_walk`) then lifts the arm; the mesh needs no
    /// second offset.
    fn carry_art(&self, race: u8) -> Vec<CarryArt> {
        let race_name = match race {
            1 => "human",
            2 => "dwarf",
            3 => "elf",
            4 => "troll",
            5 => "orc",
            6 => "darkelf",
            _ => return Vec::new(),
        };
        // (the sim's good byte, the script's mesh stem).
        let table: [(u8, &str); 11] = [
            (2, "equipment_good_stone"),
            (3, "equipment_good_log"),
            (4, "equipment_good_mithrill"),
            (7, "equipment_good_iron"),
            (18, "equipment_good_aria"),
            (11, "equipment_good_fishnet_fish"),
            (6, "equipment_good_berry_full"),
            (15, "equipment_good_mushroom_full"),
            (9, "equipment_good_hay"),
            (16, "equipment_good_meat"),
            (19, "equipment_good_lenya"),
        ];
        table
            .into_iter()
            .filter_map(|(good, base)| {
                let race_mesh = base.replacen("_good", &format!("_good_{race_name}"), 1);
                let mesh = [race_mesh, base.to_string()]
                    .into_iter()
                    .find(|m| self.exists(&format!("mesh/{m}.msb")))?;
                Some(CarryArt {
                    good,
                    mesh,
                    mount: Mount::RightHand,
                })
            })
            .collect()
    }

    /// The path of the base map of landscape texture `number`.
    pub fn landscape_texture(&self, number: u16) -> Option<&str> {
        self.landscape.get(&number).map(String::as_str)
    }

    /// Decode a texture by stem: `texture/<stem>.ktx2`, else `.dds`, else `.tga`, else the highest
    /// shipped mip level `<stem>_l<12..0>.{tga,dds}` (FORMATS §10: the engine's own probe order;
    /// the compressed KTX2 form comes first, see [`TEXTURE_EXTENSIONS`]). A stem that already
    /// carries an extension is tried without it too.
    ///
    /// The GPU form is preferred: a BC file without transparent texels comes back as
    /// [`TexturePixels::Blocks`] — the file's own blocks and mip chain, no decode, no CPU
    /// re-mipping (`docs/spec/RENDER-01-22.md`). Everything else (a Targa, an uncompressed
    /// DDS, a cut-out whose decoded path bleeds, a refused container) decodes to RGBA8 as
    /// before.
    pub fn texture(&self, stem: &str) -> Option<TextureData> {
        let found = self.texture_found(stem);
        if let Some(data) = &found {
            self.note_mask_width(data);
        }
        found
    }

    /// Note the shipped width of an HD cut-out's mask (RENDER-05-4,
    /// [`crate::cutout`]): read once per name, off the converted copy's header or the shipped
    /// file's.
    fn note_mask_width(&self, data: &TextureData) {
        let curated = self.curated.borrow();
        if !curated.has_hd(&data.name) || crate::cutout::shipped_width_known(&data.name) {
            return;
        }
        let holes = match (&data.verdicts, &data.pixels) {
            (Some(v), _) => !v.fully_opaque,
            (None, crate::scene::TexturePixels::Blocks(b)) => !b.alpha.is_fully_opaque(),
            (None, crate::scene::TexturePixels::Rgba8(_)) => true,
        };
        if !holes {
            return;
        }
        let converted = curated.converted_width(&data.name);
        drop(curated);
        let width = converted.or_else(|| {
            texture_probe_names(&data.name)
                .into_iter()
                .find_map(|name| {
                    let bytes = self.read(&format!("texture/{name}"))?;
                    sf_image::probe_shape(&bytes).ok().map(|(_, w, _)| w)
                })
        });
        if let Some(width) = width {
            crate::cutout::note_shipped_width(&data.name, width);
        }
    }

    /// [`Art::texture`] without the mask's note.
    fn texture_found(&self, stem: &str) -> Option<TextureData> {
        if self.streaming.get() {
            // The streaming load answers with the shape of the file the build would have read
            // (the curated copy first, then the shipped file), never with its pixels
            // (PERF-01-RAM).
            let bare = texture_stem(stem);
            let found = self.streamed(stem).or_else(|| {
                TEXTURE_EXTENSIONS.into_iter().find_map(|ext| {
                    let name = format!("{bare}.{ext}");
                    self.streamed(&name)
                })
            });
            if found.is_some() {
                return found;
            }
        }
        for name in texture_probe_names(stem) {
            if let Some(data) = self.texture_named(&name) {
                return Some(data);
            }
        }
        // MOD-02-38: a missing asset falls back visibly, and the log names it once.
        log_once(
            &format!("texture-missing:{stem}"),
            &format!(
                "sf-render: texture {stem}: no file in the curated folder, the install or a mod"
            ),
        );
        None
    }

    /// [`Art::texture`] that always holds its pixels, for the build-time rules that read texels
    /// (the walk surfaces' opacity, the translucent-sheet rule): under the streaming load the
    /// file is read and decoded here, once per caller (PERF-01-RAM). The scene keeps the shape
    /// only; this copy is the caller's to drop.
    pub fn texture_with_pixels(&self, stem: &str) -> Option<TextureData> {
        if !self.streaming.get() {
            return self.texture(stem);
        }
        // A mod's own file first (MOD-02-56): its pixels are what a build-time rule must read.
        if let Some(bytes) = self.mod_texture_bytes(stem) {
            if let Some(data) = self.decoded_from_bytes(texture_stem(stem), &bytes) {
                return Some(data);
            }
        }
        for name in texture_probe_names(stem) {
            if !name.contains(['/', '\\']) {
                // The curated copy first, as the build's own lookup reads it (the HD copy when
                // the setting is on, else the converted one; PERF-01-RAM).
                // `load_mip0` takes the HD copy while the setting is on and else the converted
                // one, the only copy a packed install may hold: a name the HD folder lacks
                // falls to the shipped picture, never to nothing.
                let found = self.curated.borrow().load_mip0(&name);
                if let Some(blocks) = found {
                    if let Ok(image) = blocks.decode_mip0() {
                        return TextureData::from_decoded(&name, &image).ok();
                    }
                }
            }
            if let Some(bytes) = self.read(&format!("texture/{name}")) {
                if let Some(data) = self.decoded_from_bytes(&name, &bytes) {
                    return Some(data);
                }
            }
        }
        None
    }

    /// The texture of the file `name` (a bare name, no folder): the curated copy when the
    /// folder has one, else the install's own file. The bytes come from the read-ahead when it
    /// holds them ([`Art::prefetch_textures`]) and from the source otherwise, so the two paths
    /// decode the same bytes.
    fn texture_named(&self, name: &str) -> Option<TextureData> {
        // A streamed answer has no pixels to share ([`Art::streamed`] keeps those).
        if self.streaming.get() {
            return self.texture_loaded(name);
        }
        let shared = || {
            self.figures
                .lock()
                .ok()
                .and_then(|cache| cache.held.get(name)?.upgrade())
        };
        if let Some(held) = shared() {
            return Some(held);
        }
        let one = self.loading_lock(name);
        let _one = one.as_ref().and_then(|lock| lock.lock().ok());
        if let Some(held) = shared() {
            return Some(held);
        }
        let found = self.texture_loaded(name);
        if let (Some(data), Ok(mut cache)) = (&found, self.figures.lock()) {
            if !data.pixels_released() {
                cache.held.insert(name.to_string(), data.downgrade());
            }
        }
        found
    }

    /// [`Art::texture_named`] read from the files.
    fn texture_loaded(&self, name: &str) -> Option<TextureData> {
        if !name.contains(['/', '\\']) {
            // The read-ahead answered for the curated tiers and the install's own file alike:
            // its bytes are the ones the curated path would have read (the blocks) or the
            // install's file's, told apart by the header.
            if let Some(answer) = self.prefetched_bytes(name) {
                return match answer {
                    Ok(crate::texture_source::Fetched::Blocks(blocks)) => {
                        self.curated_texture_from_blocks(name, blocks)
                    }
                    Ok(crate::texture_source::Fetched::Raw(bytes)) => {
                        self.texture_from_bytes(name, &bytes)
                    }
                    Err(reason) => {
                        eprintln!(
                            "curated: {name} unusable ({reason}); reading the shipped texture"
                        );
                        self.texture_from_source(name)
                    }
                };
            }
            if let Some(data) = self.curated_texture(name) {
                return Some(data);
            }
        }
        self.texture_from_source(name)
    }

    /// The install's own file `texture/<name>`, read ahead when it was listed.
    fn texture_from_source(&self, name: &str) -> Option<TextureData> {
        let path = format!("texture/{name}");
        if self.streaming.get() {
            // The streaming load's fallback: the curated copy's shape (the GPU path's own
            // picture), else the shipped file's shape; the pixels are read at the upload
            // (PERF-01-RAM). A consumer that needs texels at build time asks
            // [`Art::texture_with_pixels`].
            if !name.contains(['/', '\\']) {
                if let Some(shape) = self.streamed(name) {
                    return Some(shape);
                }
            }
            let bytes = self.read(&path)?;
            let (format, width, height) = sf_image::probe_shape(&bytes).ok()?;
            return self.streamed_with_texels(name, width, height, format, &bytes);
        }
        let bytes = match self.prefetched_bytes(name) {
            Some(Ok(crate::texture_source::Fetched::Raw(bytes))) => bytes,
            Some(Ok(crate::texture_source::Fetched::Blocks(blocks))) => {
                return self.curated_texture_from_blocks(name, blocks);
            }
            Some(Err(_)) => return None,
            None => self.read(&path)?,
        };
        self.texture_from_bytes(name, &bytes)
    }

    /// A curated KTX2 file read ahead and already inflated, counting the load.
    fn curated_texture_from_blocks(
        &self,
        name: &str,
        blocks: sf_image::BlockImage,
    ) -> Option<TextureData> {
        let started = Instant::now();
        let took = started.elapsed().as_nanos() as u64;
        let mut data = TextureData::from_blocks(name, blocks).ok()?;
        self.attach_key_verdicts(&mut data);
        self.update_stats(|stats| {
            stats.native += 1;
            stats.curated += 1;
            stats.block_bytes = stats.block_bytes.saturating_add(data.bytes() as u64);
            stats.decode_nanos = stats.decode_nanos.saturating_add(took);
        });
        Some(data)
    }

    /// Use the curated game folder `dir` (`None`: the install's own files only).
    pub fn set_curated_textures(&self, dir: Option<sf_assets::GamedataDir>) {
        let hd = self.curated.borrow().hd_on();
        let mut next = crate::curated::CuratedTextures::at(dir);
        next.set_hd(hd);
        *self.curated.borrow_mut() = next;
        self.forget_texture_names();
    }

    /// The `hd_textures` setting: prefer the upscaled textures when the folder has them.
    pub fn set_hd_textures(&self, on: bool) {
        self.curated.borrow_mut().set_hd(on);
        self.forget_texture_names();
    }

    /// Drop the textures the figure models kept: the folder or the HD setting changed what a
    /// name stands for, or the load is over and the models that were read ahead own theirs.
    pub fn forget_figure_textures(&self) {
        if let Ok(mut cache) = self.figures.lock() {
            cache.textures.clear();
            cache.parsed.clear();
        }
    }

    /// The file `path` parsed by `parse`, once for the art and its clones until
    /// [`Art::forget_figure_textures`] (PERF-01-92): the models and objects of one load
    /// name the same meshes, rigs and movies many times over. `None` when the file is missing
    /// or does not parse.
    fn parsed<T: std::any::Any + Send + Sync>(
        &self,
        path: &str,
        parse: impl FnOnce(&[u8]) -> Option<T>,
    ) -> Option<std::sync::Arc<T>> {
        let known = self
            .figures
            .lock()
            .ok()
            .and_then(|cache| cache.parsed.get(path).cloned());
        if let Some(known) = known {
            return known.and_then(|file| file.downcast::<T>().ok());
        }
        let bytes = if self.vfs.resolve_probe(path).is_some() {
            self.read(path)
        } else {
            // LOG-MISSES: absence is answered from the install's name index; no archive read
            // is attempted for a name no mount serves.
            None
        };
        let found = bytes.as_deref().and_then(parse).map(std::sync::Arc::new);
        use std::sync::atomic::Ordering::Relaxed;
        MODEL_LOOKUPS.fetch_add(1, Relaxed);
        if found.is_none() {
            MODEL_MISSES.fetch_add(1, Relaxed);
            // MOD-02-38: a mesh that is missing or unreadable is named once, not silently black.
            // LOG-MISSES: a clip candidate's absence is the lookup's normal answer (the engine's
            // non-strict library candidates, most of which a set does not ship) - the one line a
            // model build owes is the figure without any clip (`clips_of`), not one per
            // candidate. A clip that is served and does not parse still gets its line.
            let absent_clip =
                bytes.is_none() && path.starts_with("animation/") && path.ends_with(".bob");
            if !absent_clip {
                log_once(
                    &format!("file:{path}"),
                    &format!(
                        "sf-render: {path}: {}",
                        if bytes.is_some() {
                            "does not parse"
                        } else {
                            "is not served by the install or a mod"
                        }
                    ),
                );
            }
        }
        if let Ok(mut cache) = self.figures.lock() {
            let kept = found.clone().map(|file| file as Parsed);
            cache.parsed.insert(path.to_string(), kept);
        }
        found
    }

    /// Every model file this art was asked for so far (meshes, bindings, rigs, movies), sorted,
    /// with whether it was served: what a loader read and what it missed (the birds' test,
    /// BIRDS-01-4).
    pub fn model_files_asked(&self) -> Vec<(String, bool)> {
        let mut out: Vec<(String, bool)> = self
            .figures
            .lock()
            .map(|cache| {
                cache
                    .parsed
                    .iter()
                    .map(|(path, file)| (path.clone(), file.is_some()))
                    .collect()
            })
            .unwrap_or_default();
        out.sort();
        out
    }

    /// The mesh at `path`, parsed once ([`Art::parsed`]).
    pub fn msb(&self, path: &str) -> Option<std::sync::Arc<sf_assets::MsbDocument>> {
        self.parsed(path, |b| sf_assets::MsbDocument::parse(b).ok())
    }

    /// The skin binding file at `path`, parsed once ([`Art::parsed`]).
    pub fn bsi(&self, path: &str) -> Option<std::sync::Arc<sf_assets::BsiDocument>> {
        self.parsed(path, |b| sf_assets::BsiDocument::parse(b).ok())
    }

    /// The rig at `path`, parsed once ([`Art::parsed`]).
    pub fn bor(&self, path: &str) -> Option<std::sync::Arc<sf_assets::BorDocument>> {
        self.parsed(path, |b| sf_assets::BorDocument::parse(b).ok())
    }

    /// The movie at `path` as a clip, read and converted once for the art's life: a movie
    /// many (base, kind, grip) lookups fall back to is one set of keys (PERF-01-108).
    pub fn movie(&self, path: &str) -> Option<Animation> {
        let known = self
            .figures
            .lock()
            .ok()
            .and_then(|cache| cache.movies.get(path).cloned());
        if let Some(known) = known {
            return known;
        }
        let made = self.bob(path).map(|doc| Animation::from_bob(&doc));
        if let Ok(mut cache) = self.figures.lock() {
            cache.movies.insert(path.to_string(), made.clone());
        }
        made
    }

    /// The movie at `path`, parsed once ([`Art::parsed`]).
    pub fn bob(&self, path: &str) -> Option<std::sync::Arc<sf_assets::BobDocument>> {
        self.parsed(path, |b| sf_assets::BobDocument::parse(b).ok())
    }

    /// Forget what a texture name stands for: the folder or the HD setting changed.
    fn forget_texture_names(&self) {
        if let Ok(mut cache) = self.figures.lock() {
            cache.textures.clear();
            cache.held.clear();
            cache.shapes.clear();
        }
    }

    /// [`Art::texture`] for a figure model's build: the second model that draws the same file
    /// (another dressing of the unit, hitch-final) takes the first one's decode and **shares its
    /// buffer**. Under the streaming load the textures are shapes and nothing is kept; past
    /// [`FIGURE_TEXTURE_CACHE_BYTES`] of textures only the cache holds, those are dropped.
    pub fn figure_texture(&self, name: &str) -> Option<TextureData> {
        if self.streaming.get() {
            return self.texture(name);
        }
        if let Ok(cache) = self.figures.lock() {
            if let Some(found) = cache.textures.get(name) {
                return found.clone();
            }
        }
        let data = self.texture(name);
        if let Ok(mut cache) = self.figures.lock() {
            cache.decodes += 1;
            cache.textures.insert(name.to_string(), data.clone());
            let alone = |t: &Option<TextureData>| match t {
                Some(t) if !t.pixels_shared() => t.bytes(),
                _ => 0,
            };
            // The new entry is not held by its asker yet: it is not counted.
            let unreferenced: usize = cache
                .textures
                .iter()
                .filter(|(n, _)| n.as_str() != name)
                .map(|(_, t)| alone(t))
                .sum();
            if unreferenced > FIGURE_TEXTURE_CACHE_BYTES {
                cache.textures.retain(|n, t| n == name || alone(t) == 0);
            }
        }
        data
    }

    /// How many textures the figure models really read and decoded (not served from the cache).
    pub fn figure_texture_decodes(&self) -> u64 {
        self.figures.lock().map_or(0, |c| c.decodes)
    }

    /// The movies the figure libraries register, read from the install's (or a mod's) script once
    /// for the art and its clones.
    pub fn movie_libraries(&self) -> std::sync::Arc<MovieLibraries> {
        let known = self
            .figures
            .lock()
            .ok()
            .and_then(|cache| cache.libraries.clone());
        if let Some(known) = known {
            return known;
        }
        let mut names: std::collections::BTreeSet<String> = self
            .items
            .values()
            .map(|item| item.animset.clone())
            .filter(|name| !name.is_empty())
            .collect();
        // The hero bodies' rows name no library: the script gives them these two.
        names.extend(["figure_hero_male", "figure_hero_female"].map(String::from));
        let vfs = std::sync::Arc::clone(&self.vfs);
        let made = MovieLibraries::load(
            &|path| self.read(path),
            move |stem| vfs.resolve(&format!("animation/{stem}.bob")).is_some(),
            &names,
        );
        for note in &made.notes {
            log_once(
                &format!("movie-library:{note}"),
                &format!("sf-render: {note}"),
            );
        }
        let made = std::sync::Arc::new(made);
        match self.figures.lock() {
            // Two models built at once may both have read it; the first answer is everyone's.
            Ok(mut cache) => std::sync::Arc::clone(cache.libraries.get_or_insert(made)),
            Err(_) => made,
        }
    }

    /// The library an item's `animset` names, `None` when the script registers none by that name.
    pub fn movie_library(&self, animset: &str) -> Option<std::sync::Arc<MovieLibrary>> {
        if animset.is_empty() {
            return None;
        }
        self.movie_libraries().get(animset)
    }

    /// The clips of a library's row, in its variants' order.
    pub fn row_clips(&self, row: &MovieRow) -> Vec<Animation> {
        row.files
            .iter()
            .filter_map(|stem| self.movie(&format!("animation/{stem}.bob")))
            .collect()
    }

    /// The further variants of a movie (`<base>_<name>.bob` for each name of
    /// [`ClipKind::variants_for`] that ships), read once per base and kind.
    pub fn variant_clips(&self, base: &str, kind: ClipKind) -> Vec<Animation> {
        let key = (base.to_string(), kind);
        if let Ok(cache) = self.figures.lock() {
            if let Some(found) = cache.variants.get(&key) {
                return found.clone();
            }
        }
        let shipped: Vec<Animation> = kind
            .variants_for(base)
            .iter()
            .filter_map(|name| self.movie(&format!("animation/{base}_{name}.bob")))
            .collect();
        if let Ok(mut cache) = self.figures.lock() {
            cache.variants.insert(key, shipped.clone());
        }
        shipped
    }

    /// The movies `base` gets from another library ([`crate::carried_clip`], ours), made once: here
    /// with the variety of figures on, else not before [`Art::make_carried_clips`].
    pub fn carried_clips(&self, base: &str) -> CarriedClips {
        let clips = self
            .figures
            .lock()
            .map(|mut cache| cache.carried.entry(base.to_string()).or_default().clone())
            .unwrap_or_default();
        if crate::figure_look::enabled() {
            clips.get_or_init(|| crate::carried_clip::carried_clips(self, base));
        }
        clips
    }

    /// The libraries in use whose carried movies are not made yet.
    fn unmade_carried(&self) -> Vec<(String, CarriedClips)> {
        self.figures
            .lock()
            .map(|cache| {
                let unmade = cache.carried.iter().filter(|(_, c)| c.get().is_none());
                unmade.map(|(base, c)| (base.clone(), c.clone())).collect()
            })
            .unwrap_or_default()
    }

    /// Whether a model in use was loaded with the variety of figures off and lacks its carried
    /// movies.
    pub fn lacks_carried_clips(&self) -> bool {
        !self.unmade_carried().is_empty()
    }

    /// Make the carried movies of every library in use that lacks them; how many libraries got
    /// some. The models have them from then on. For a thread of its own ([`Art::detached`]).
    pub fn make_carried_clips(&self) -> usize {
        let made = self.unmade_carried().into_iter().filter(|(base, clips)| {
            !clips
                .get_or_init(|| crate::carried_clip::carried_clips(self, base))
                .is_empty()
        });
        made.count()
    }

    /// The texture named `name` from the curated folder as the GPU's block form, counting the
    /// load; `None` when the folder has no usable file (the caller reads the original).
    fn curated_texture(&self, name: &str) -> Option<TextureData> {
        // The folder is flat: a name in a sub-folder of `texture/` is never its namesake.
        if name.contains(['/', '\\']) {
            return None;
        }
        let started = Instant::now();
        let (blocks, _, verdicts) = self.curated.borrow().load_with_verdicts(name)?;
        let took = started.elapsed().as_nanos() as u64;
        let mut data = TextureData::from_blocks(name, blocks).ok()?;
        if data.verdicts.is_none() && !self.streaming.get() {
            data.verdicts = verdicts.map(|v| self.copy_verdicts(name, key_verdicts(v)));
            // A copy without the key is judged from its texels later; a sheet's says so now.
            if data.verdicts.is_none() && self.copy_of_black_sheet(name) {
                let own = crate::scene::TexelVerdicts::from_texels(&data);
                data.verdicts = Some(self.copy_verdicts(name, own));
            }
        }
        self.update_stats(|stats| {
            stats.native += 1;
            stats.curated += 1;
            stats.block_bytes = stats.block_bytes.saturating_add(data.bytes() as u64);
            stats.decode_nanos = stats.decode_nanos.saturating_add(took);
        });
        Some(data)
    }

    /// The HD copy of the file `name` (any folder of the install) when the setting is on and the
    /// HD folder holds its stem; never the converted tier (a sub-folder file is not converted).
    fn curated_hd_texture(&self, name: &str) -> Option<TextureData> {
        let started = Instant::now();
        let (blocks, source) = {
            let curated = self.curated.borrow();
            if !curated.hd_on() {
                return None;
            }
            let found = curated.load_hd(name)?;
            // The streaming load answers with the shape of the very file this would read, and
            // the alpha class its blocks carry (PERF-01-RAM).
            if self.streaming.get() {
                return self.streamed_from_blocks(name, found.0);
            }
            found
        };
        debug_assert_eq!(source, crate::curated::Source::Hd);
        let took = started.elapsed().as_nanos() as u64;
        let mut data = TextureData::from_blocks(name, blocks).ok()?;
        self.attach_key_verdicts(&mut data);
        self.update_stats(|stats| {
            stats.native += 1;
            stats.curated += 1;
            stats.block_bytes = stats.block_bytes.saturating_add(data.bytes() as u64);
            stats.decode_nanos = stats.decode_nanos.saturating_add(took);
        });
        Some(data)
    }

    /// Decode a texture by full virtual path, the GPU form preferred ([`Art::texture`]).
    pub fn texture_at(&self, path: &str) -> Option<TextureData> {
        let name = path.rsplit('/').next().unwrap_or(path);
        // The terrain's ground tiles live in `texture/terrain/` (256 px at the largest level);
        // the HD folder keeps their upscales under the file's stem (`<ground>_l8`), which the flat
        // lookup below never sees because it refuses sub-folder names (ASSETS-02 r45).
        if path.starts_with("texture/terrain/") {
            // The streaming load answers with the shape of the very file this would read (the
            // HD upscale, else the converted copy, else the shipped tile; PERF-01-RAM).
            if self.streaming.get() {
                let curated = self.curated.borrow();
                if let Some((format, width, height)) =
                    curated.hd_shape(name).or_else(|| curated.shape(name))
                {
                    return TextureData::streamed(name, width, height, format);
                }
                drop(curated);
                if let Some(bytes) = self.read(path) {
                    if let Ok((format, width, height)) = sf_image::probe_shape(&bytes) {
                        return TextureData::streamed(name, width, height, format);
                    }
                }
            } else if let Some(hd) = self.curated_hd_texture(name) {
                return Some(hd);
            }
        }
        if let Some(flat) = path.strip_prefix("texture/") {
            return self.texture_named(flat);
        }
        let bytes = match self.prefetched_bytes(name) {
            Some(Ok(crate::texture_source::Fetched::Raw(bytes))) => bytes,
            Some(Ok(crate::texture_source::Fetched::Blocks(blocks))) => {
                return self.curated_texture_from_blocks(name, blocks);
            }
            Some(Err(_)) => return None,
            None => self.read(path)?,
        };
        self.texture_from_bytes(name, &bytes)
    }

    /// A terrain ground level by full virtual path (`texture/terrain/<ground>_l<N>.tga`): its HD
    /// upscale when there is one, else the shipped file decoded as it is. Never the cut-out
    /// path: a ground's alpha is its blend strip, and the cut-out bleed smears the colour under
    /// the strip into bars (`texprep::is_terrain_level`, round 46).
    pub fn terrain_texture_at(&self, path: &str) -> Option<TextureData> {
        self.terrain_texture_in_tier(path, true)
    }

    /// The `hd_textures` setting as last set.
    pub fn has_hd_texture_setting(&self) -> bool {
        self.curated.borrow().hd_on()
    }

    /// Whether the HD setting is on and the HD folder holds the stem of the file `name`.
    pub fn has_hd_texture(&self, name: &str) -> bool {
        self.curated.borrow().has_hd(name)
    }

    /// Whether the HD folder holds a **generated normal map** for the texture `stem`
    /// (`<stem>_n.ktx2`, ours, RENDER-01-90) and the HD setting is on. A cheap set
    /// lookup, so a material build can ask it for every texture without a file probe.
    pub fn has_normal_texture(&self, stem: &str) -> bool {
        self.curated
            .borrow()
            .has_hd(&format!("{}_n", texture_stem(stem)))
    }

    /// The generated normal map of `stem` (a scene texture in the `x` red, `y` green layout the
    /// renderer samples, BC5 in the HD tier), or `None` when the folder has no such file.
    pub fn normal_texture(&self, stem: &str) -> Option<TextureData> {
        if !self.has_normal_texture(stem) {
            return None;
        }
        let name = format!("{}_n", texture_stem(stem));
        self.texture(&name)
    }

    /// [`Art::normal_texture`] with the file's **whole mip chain**, for a build-time caller that
    /// uploads the map itself (the terrain's normal bundle, `RENDER-01-83`): the streaming lookup
    /// answers with the file's shape only until the scene streams it in, which a ground array
    /// written here would take for an empty picture.
    pub fn normal_texture_blocks(&self, stem: &str) -> Option<TextureData> {
        if !self.has_normal_texture(stem) {
            return None;
        }
        let name = format!("{}_n", texture_stem(stem));
        let (blocks, _) = self.curated.borrow().load_hd(&name)?;
        TextureData::from_blocks(name, blocks).ok()
    }

    /// [`Art::terrain_texture_at`] with the tier chosen by the caller: `hd == false` reads the
    /// shipped level even when an HD copy exists. The terrain takes all its grounds from one
    /// tier (RENDER-01-T1, O5-33): a ground drawn HD beside one drawn from the shipped file - or
    /// an HD base under a shipped `...D` strip - reads as overlapping patches.
    pub fn terrain_texture_in_tier(&self, path: &str, hd: bool) -> Option<TextureData> {
        if !hd {
            return self.decoded_texture_at(path);
        }
        let name = path.rsplit('/').next().unwrap_or(path);
        // A ground level is never streamed (PERF-01-RAM): it is a small, CPU-decoded set and the
        // terrain pipeline reads its texels; both load modes answer the same file, decoded. The
        // HD copy is read as its blocks and decoded here, not through the cut-out path.
        if self.streaming.get() {
            // The HD copy as its blocks, decoded here: the same picture, never a shape.
            if let Some(blocks) = self.curated.borrow().load_hd(name).map(|(b, _)| b) {
                return self.decoded_from_blocks(name, blocks);
            }
        } else if let Some(hd) = self.curated_hd_texture(name) {
            return Some(hd);
        }
        self.decoded_texture_at(path)
    }

    /// The picture of the ground material named `name` (a block's base or second name,
    /// `landscape_island_001_based`), as the engine's texture manager finds it (MAP-01-T2,
    /// 0x008A34F0 -> 0x0079A370 -> 0x0079AC10): `texture/<name>.dds`, and only without one the
    /// `texture/<name>_l<12..0>.tga` levels, at the file's own size with its own mip chain. The
    /// `texture/terrain/<name>_l<N>.tga` levels are the far chart's thumbnails (0x008A18D0) and
    /// stand in here only when the install has neither.
    ///
    /// Before the install's own file come the copies that replace it: a mod layer's
    /// (`textures_hd/` while `hd`, then `textures/`), then a file another mount put over the
    /// shipped one ([`Art::ground_replaced`]), then - while `hd` - the HD folder's copy of the
    /// `.dds` (the HRT pack) and our own upscale of the ground's largest level.
    pub fn ground_file(&self, name: &str, hd: bool) -> Option<GroundFile> {
        let stem = name.to_ascii_lowercase();
        let layers = sf_assets::Sources::layers_only();
        let ktx2 = |file: String| {
            let blocks = crate::curated::blocks_of(&layers.read(&file)?).ok()?;
            GroundFile::blocks(file, blocks)
        };
        if hd {
            if let Some(found) = ktx2(format!("textures_hd/{stem}.ktx2")) {
                return Some(found);
            }
        }
        if let Some(found) = ktx2(format!("textures/{stem}.ktx2")) {
            return Some(found);
        }
        let own = self.ground_own_path(&stem);
        if let Some(path) = own.as_deref().filter(|p| self.ground_replaced(&stem, p)) {
            if let Some(found) = self.ground_from(path) {
                return Some(found);
            }
        }
        if hd {
            let curated = self.curated.borrow();
            let levels = (1..=12).rev().map(|level| format!("{stem}_l{level}"));
            for file in std::iter::once(stem.clone()).chain(levels) {
                if let Some((blocks, _)) = curated.load_hd(&file) {
                    let mut found = GroundFile::blocks(format!("textures_hd/{file}.ktx2"), blocks)?;
                    found.mirrored = file != stem;
                    return Some(found);
                }
            }
        }
        own.and_then(|path| self.ground_from(&path))
    }

    /// The install path that serves the ground `stem`: the engine's own order (0x0079AC10), then
    /// the chart's largest level.
    fn ground_own_path(&self, stem: &str) -> Option<String> {
        // A mod may ship the compressed form the build prefers (`texture_probe_names`).
        let dds = ["ktx2", "dds"].map(|ext| format!("texture/{stem}.{ext}"));
        dds.into_iter()
            .chain((0..=12).rev().map(|l| format!("texture/{stem}_l{l}.tga")))
            .chain(Self::chart_levels(stem))
            .find(|path| self.exists(path))
    }

    /// The far chart's thumbnails of a ground, the largest first.
    fn chart_levels(stem: &str) -> impl Iterator<Item = String> + '_ {
        (1..=12)
            .rev()
            .map(move |l| format!("texture/terrain/{stem}_l{l}.tga"))
    }

    /// Whether `path` was put over the shipped ground: it comes from another mount than the
    /// ground's own chart levels, which no texture replacement ships (HRT has none). Two paks are
    /// the shipped game's own split, not a replacement.
    fn ground_replaced(&self, stem: &str, path: &str) -> bool {
        use sf_io::vfs::MountSource::Pak;
        let Some(chart) = Self::chart_levels(stem).find_map(|p| self.vfs.serving_mount(&p)) else {
            return false;
        };
        self.vfs.serving_mount(path).is_some_and(|mount| {
            mount.id != chart.id && !matches!((&mount.source, &chart.source), (Pak(_), Pak(_)))
        })
    }

    /// The ground file at `path`: its own blocks with the file's own chain when they reach the
    /// last whole block, else decoded.
    fn ground_from(&self, path: &str) -> Option<GroundFile> {
        let bytes = self.read(path)?;
        let blocks = if sf_image::ktx2::Ktx2Image::is_ktx2(&bytes) {
            crate::curated::blocks_of(&bytes).ok()
        } else {
            sf_image::BlockImage::parse(&bytes).ok()
        };
        if let Some(found) = blocks.and_then(|b| GroundFile::blocks(path.to_string(), b)) {
            self.update_stats(|stats| {
                stats.native += 1;
                stats.block_bytes = stats.block_bytes.saturating_add(found.data.bytes() as u64);
            });
            return Some(found);
        }
        let mut data = self.decoded_texture_at(path)?;
        data.name = path.to_string();
        Some(GroundFile {
            data,
            mirrored: path.starts_with("texture/terrain/"),
        })
    }

    /// A texture by stem that always decodes to RGBA8, for the consumers that read texels on
    /// the CPU (the effect atlas, the environment maps, the terrain blend, the minimap): the HD
    /// copy first while the setting is on, then the converted one, then the install's own file
    /// (`docs/spec/ASSETS-02-CURATED.md` ASSETS-02-R28-hdload30-1). The blocks are decoded here,
    /// so a consumer sees the same picture the GPU path uploads - before this rule the effect
    /// sprites, the sky and cloud layers, the water normals, the lava and the minimap jumped back
    /// to the shipped 256/512 px file whenever the HD setting was on.
    pub fn decoded_texture(&self, stem: &str) -> Option<TextureData> {
        // The HD copy first while the setting is on: a stem the curated folder holds is read from
        // there, its mip 0 decoded here. The stem drops a folder (`water/wm_0000` ->
        // `wm_0000`), as the curated folder is flat. With the setting off the install's own file
        // is read, as before (the converted tier equals it and is for the GPU path).
        let bare = texture_stem(stem);
        // A mod's own file wins over the curated copy of the base game (MOD-02-56).
        if let Some(bytes) = self.mod_texture_bytes(bare) {
            if let Some(data) = self.decoded_from_bytes(bare, &bytes) {
                return Some(data);
            }
        }
        if let Some(blocks) = self.curated.borrow().load_hd_mip0(bare) {
            if let Some(data) = self.decoded_from_blocks(bare, blocks) {
                return Some(data);
            }
        }
        for name in texture_probe_names(stem) {
            let path = format!("texture/{name}");
            if let Some(bytes) = self.read(&path) {
                if let Some(data) = self.decoded_from_bytes(&name, &bytes) {
                    return Some(data);
                }
            }
        }
        // A packed install drops the install file a converted twin serves (ASSETS-02-5): the
        // converted copy is the picture then, not a miss.
        if let Some(blocks) = self.curated.borrow().load_mip0(bare) {
            if let Some(data) = self.decoded_from_blocks(bare, blocks) {
                return Some(data);
            }
        }
        None
    }

    /// [`Art::decoded_texture`] by full virtual path.
    pub fn decoded_texture_at(&self, path: &str) -> Option<TextureData> {
        let bytes = self.read(path)?;
        let name = path.rsplit('/').next().unwrap_or(path);
        self.decoded_from_bytes(name, &bytes)
    }

    /// The bytes as a [`TextureData`], the shipped blocks when the decoded path would not
    /// have altered them; counts the load in the texture phase's stats.
    ///
    /// The gate is the alpha coverage: a BC file with no transparent texel uploads as its own
    /// blocks (the GPU decodes what the CPU decode would have, and the file's own mip chain
    /// replaces the CPU one); a cut-out stays decoded, because the bleed and the alpha-weighted
    /// chain (`crate::texprep`, RENDER-01-03) run on pixels the shipped blocks do not carry.
    fn texture_from_bytes(&self, name: &str, bytes: &[u8]) -> Option<TextureData> {
        let started = Instant::now();
        if sf_image::ktx2::Ktx2Image::is_ktx2(bytes) {
            // A curated file (the build's source, or a block image written back as KTX2 for the
            // streaming upload, PERF-01-RAM): the GPU's blocks, as the curated path reads it.
            let blocks = crate::curated::blocks_of(bytes).ok()?;
            return self.curated_texture_from_blocks(name, blocks);
        }
        let parsed = sf_image::BlockImage::parse(bytes).ok();
        let took = started.elapsed().as_nanos() as u64;
        match parsed.filter(|blocks| blocks.alpha.is_fully_opaque()) {
            Some(blocks) => {
                // A black texture is named once: a mod's file that decodes to nothing is the
                // reason a picture is black, and it must not be silent (MOD-02-38).
                if blocks
                    .levels
                    .first()
                    .is_some_and(|level| level.data.iter().all(|b| *b == 0))
                {
                    log_once(
                        &format!("texture-black:{name}"),
                        &format!("sf-render: texture {name}: every block is zero (black)"),
                    );
                }
                let data = TextureData::from_blocks(name, blocks).ok()?;
                self.update_stats(|stats| {
                    stats.native += 1;
                    stats.block_bytes = stats.block_bytes.saturating_add(data.bytes() as u64);
                    stats.decode_nanos = stats.decode_nanos.saturating_add(took);
                });
                Some(data)
            }
            None => self.decoded_from_bytes(name, bytes),
        }
    }

    /// The bytes decoded to RGBA8, however the file stores them.
    /// A curated block image decoded to RGBA8, for a CPU consumer under the streaming load (a
    /// ground level; PERF-01-RAM). Counted as a decoded load.
    fn decoded_from_blocks(&self, name: &str, blocks: sf_image::BlockImage) -> Option<TextureData> {
        let started = Instant::now();
        let image = blocks.decode_mip0().ok()?;
        let took = started.elapsed().as_nanos() as u64;
        let data = TextureData::from_decoded(name, &image).ok()?;
        self.update_stats(|stats| {
            stats.decoded += 1;
            stats.decoded_bytes = stats.decoded_bytes.saturating_add(data.bytes() as u64);
            stats.decode_nanos = stats.decode_nanos.saturating_add(took);
        });
        Some(data)
    }

    fn decoded_from_bytes(&self, name: &str, bytes: &[u8]) -> Option<TextureData> {
        if sf_image::ktx2::Ktx2Image::is_ktx2(bytes) {
            // A KTX2 file asked of a consumer that reads texels (the environment maps, the
            // terrain blend, the minimap, a mod's replaced texture): its blocks are decoded here,
            // so a mod may ship the compressed form the build itself prefers.
            let blocks = match crate::curated::blocks_of(bytes) {
                Ok(blocks) => blocks,
                Err(e) => {
                    log_once(
                        &format!("texture-undecodable:{name}"),
                        &format!("sf-render: texture {name}: its KTX2 blocks do not read ({e})"),
                    );
                    return None;
                }
            };
            return self.decoded_from_blocks(name, blocks);
        }
        let started = Instant::now();
        let image = match sf_image::decode(bytes) {
            Ok(image) => image,
            Err(e) => {
                log_once(
                    &format!("texture-undecodable:{name}"),
                    &format!(
                        "sf-render: texture {name}: {} byte(s) do not decode ({e})",
                        bytes.len()
                    ),
                );
                return None;
            }
        };
        let took = started.elapsed().as_nanos() as u64;
        if image.pixels.iter().all(|b| *b == 0) {
            log_once(
                &format!("texture-black:{name}"),
                &format!("sf-render: texture {name}: decodes to pure black"),
            );
        }
        let data = TextureData::from_decoded(name, &image).ok()?;
        self.update_stats(|stats| {
            stats.decoded += 1;
            stats.decoded_bytes = stats.decoded_bytes.saturating_add(data.bytes() as u64);
            stats.decode_nanos = stats.decode_nanos.saturating_add(took);
        });
        Some(data)
    }

    fn update_stats(&self, update: impl FnOnce(&mut TextureStats)) {
        update(&mut self.stats.borrow_mut());
    }

    /// The stats of the texture loads so far, and reset them (the scene builder takes the
    /// texture phase's numbers once the scene is built).
    pub fn take_texture_stats(&self) -> TextureStats {
        std::mem::take(&mut *self.stats.borrow_mut())
    }

    /// Load the clip of `kind` for a figure: the first candidate that ships under any of the
    /// `bases` (`<base>_<candidate>.bob`).
    pub fn clip(&self, bases: &[&str], kind: ClipKind) -> Option<Animation> {
        self.clip_for(bases, kind, Grip::default())
    }

    /// [`Art::clip`] for a figure that holds `grip`: an attack picks the weapon's movie first
    /// ([`Grip::attack_names`]) and falls back to the generic list.
    pub fn clip_for(&self, bases: &[&str], kind: ClipKind, grip: Grip) -> Option<Animation> {
        // The clip is a function of the files and the arguments: kept for the next variant.
        let key = (bases.join("|"), kind, grip);
        if let Ok(cache) = self.figures.lock() {
            if let Some(found) = cache.clips.get(&key) {
                return found.clone();
            }
        }
        let found = self.clip_for_uncached(bases, kind, grip);
        if let Ok(mut cache) = self.figures.lock() {
            cache.clips.insert(key, found.clone());
        }
        found
    }

    fn clip_for_uncached(&self, bases: &[&str], kind: ClipKind, grip: Grip) -> Option<Animation> {
        let mut names: Vec<&str> = Vec::new();
        match kind {
            ClipKind::Attack => names.extend(grip.attack_names()),
            ClipKind::Aim => names.extend(grip.shot_names(true)),
            ClipKind::Shoot => names.extend(grip.shot_names(false)),
            _ => {}
        }
        for base in bases.iter().filter(|b| !b.is_empty()) {
            let mut names = names.clone();
            names.extend_from_slice(kind.candidates_for(base));
            for name in &names {
                // The library registers `attack<name>` when it ships, else `<name>` (Attack
                // lists hold bare names; an empty one is the plain `attack`).
                let candidates = if kind == ClipKind::Attack {
                    [format!("attack{name}"), (*name).to_string()]
                } else {
                    [(*name).to_string(), String::new()]
                };
                for c in candidates.iter().filter(|c| !c.is_empty()) {
                    let path = format!("animation/{base}_{c}.bob");
                    if let Some(clip) = self.movie(&path) {
                        return Some(clip);
                    }
                }
            }
        }
        None
    }
}

/// The time the streamed textures' verdict decodes cost, logged every 100 calls with
/// `OPENFORCE_VERDICT_LOG` (PERF-01-RAM: the owner's folder lacks `OFVerdicts`).
fn verdict_clock(nanos: u64) {
    use std::sync::atomic::{AtomicU64, Ordering};
    static TOTAL: AtomicU64 = AtomicU64::new(0);
    static CALLS: AtomicU64 = AtomicU64::new(0);
    if std::env::var_os("OPENFORCE_VERDICT_LOG").is_none() {
        return;
    }
    let total = TOTAL.fetch_add(nanos, Ordering::Relaxed) + nanos;
    let calls = CALLS.fetch_add(1, Ordering::Relaxed) + 1;
    if calls.is_multiple_of(100) {
        eprintln!("verdicts: {calls} decodes, {:.1} ms", total as f64 / 1.0e6);
    }
}
#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod tests {
    use super::sort_paks;
    use std::path::PathBuf;

    #[test]
    fn archives_mount_by_number_not_by_name() {
        let mut paks: Vec<PathBuf> = ["sf8", "sf32", "sf2", "sf10", "sf0", "sf9", "extra"]
            .iter()
            .map(|n| PathBuf::from(format!("pak/{n}.pak")))
            .collect();
        sort_paks(&mut paks);
        let order: Vec<_> = paks
            .iter()
            .map(|p| p.file_stem().unwrap().to_str().unwrap().to_string())
            .collect();
        // The patch archive sf32 mounts after sf8 and sf9, so it shadows them.
        assert_eq!(order, ["sf0", "sf2", "sf8", "sf9", "sf10", "sf32", "extra"]);
    }

    /// A mod's texture ships as the compressed `.ktx2`; the probe order must put it before the
    /// `.dds`/`.tga` the base game ships under the same stem, or the base file (a different key,
    /// so the mount order cannot decide) would always win (`docs/MODS.md` §4).
    #[test]
    fn a_mods_ktx2_is_probed_before_the_dds_and_the_tga() {
        use super::{texture_probe_names, texture_stem};
        assert_eq!(texture_stem("grass_01.dds"), "grass_01");
        assert_eq!(texture_stem("grass_01.tga"), "grass_01");
        assert_eq!(texture_stem("grass_01.ktx2"), "grass_01");
        assert_eq!(texture_stem("grass_01"), "grass_01");

        let names = texture_probe_names("grass_01");
        assert_eq!(names.first().map(String::as_str), Some("grass_01.ktx2"));
        assert_eq!(names.get(1).map(String::as_str), Some("grass_01.dds"));
        assert_eq!(names.get(2).map(String::as_str), Some("grass_01.tga"));
        // Then the shipped mip levels, the engine's own order.
        assert!(names.contains(&"grass_01_l12.tga".to_string()));
        assert!(names.contains(&"grass_01_l0.dds".to_string()));
        // A stem that already carries an extension is probed without it.
        assert_eq!(
            texture_probe_names("grass_01.dds")
                .first()
                .map(String::as_str),
            Some("grass_01.ktx2")
        );
    }

    /// The read-ahead's sink refuses a span past the file before reserving it: the length comes
    /// from a PAK entry table (2026-12-12 audit, P1).
    #[test]
    fn read_through_refuses_a_span_past_the_file() {
        let dir = std::env::temp_dir().join(format!("openforce-art-read-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("a.bin");
        std::fs::write(&path, b"12345678").unwrap();
        let mut held = None;
        assert_eq!(
            super::read_through(&mut held, &path, 2, 3).unwrap(),
            b"345",
            "inside the file the bytes come through the held handle"
        );
        let err = super::read_through(&mut held, &path, 4, 12).expect_err("past the end");
        assert!(err.to_string().contains("past the end"), "{err}");
        assert!(super::read_through(&mut held, &path, u64::MAX, 4).is_err());
        std::fs::remove_dir_all(&dir).ok();
    }
}
