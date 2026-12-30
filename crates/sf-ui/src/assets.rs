// SPDX-License-Identifier: GPL-3.0-or-later
//! Where the UI art comes from: a byte source, decoded textures and the texture-name probe.
//!
//! A screen never touches the file system. It asks an [`AssetLoader`] for a mesh or a texture
//! *stem* and the loader reads the bytes from an [`AssetSource`] (an unpacked tree in the tests
//! and tools, the mounted [`Vfs`] in the game) and caches the decoded pixels.
//!
//! # Texture names (`UI-01-03`)
//!
//! A skin mesh names a texture stem (`ui_mainmenu25`). The shipped file for a stem is rarely
//! `<stem>.dds`: the engine's loader probes `<stem>.tga`, `<stem>.dds`, then `<stem>_l12.tga`
//! down to `<stem>_l0.tga` and takes the first that exists (`sf_assets::texture`, the loader at
//! RVA `0x5D4D80`). [`texture_candidates`] is that order, and `.dds` twins of the `_l<n>` files
//! are tried after the `.tga` of the same level.

use std::collections::{BTreeSet, HashMap};
use std::path::PathBuf;
use std::rc::Rc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, Weak};

use sf_assets::MsbDocument;
use sf_io::vfs::Vfs;
use sf_render::{err, ErrorKind, R};

use crate::skin::Skin;

/// A read-only byte source addressed by a relative, `/`-separated path
/// (`mesh/ui_mainmenu_bg_sf1.msb`, `texture/ui_mainmenu0_l8.tga`).
pub trait AssetSource {
    /// The bytes of `path`, or `None` when this source does not hold it.
    fn read(&self, path: &str) -> Option<Vec<u8>>;

    /// Whether `path` comes from a mod: a converted copy of the shipped file must not stand in
    /// for it ([`AssetLoader::skin_texture`]).
    fn overridden(&self, _path: &str) -> bool {
        false
    }

    /// Every layer's copy of `path`, the winning one first: for a caller that has to know
    /// what an override replaces (the cursors' shipped size).
    fn copies(&self, path: &str) -> Vec<Vec<u8>> {
        self.read(path).into_iter().collect()
    }
}

/// Where the upscaled UI sheets come from (ours, ASSETS-02-1): the HD folder's KTX2
/// bytes for a texture stem, or `None` (the HD setting is off, or the folder has no copy).
pub type HdSheets = Box<dyn Fn(&str) -> Option<Vec<u8>> + Send>;

/// How many UI sheets drew from the HD folder, and how many HD copies were refused, since the
/// process started (the scenario probe `textures.ui`).
static HD_SHEETS_SERVED: AtomicU64 = AtomicU64::new(0);
static HD_SHEETS_REFUSED: AtomicU64 = AtomicU64::new(0);

/// Say once a run which sheet's HD copy was refused: the art draws as shipped, and the log
/// names the file to look at.
fn note_refused(stem: &str) {
    static SAID: Mutex<BTreeSet<String>> = Mutex::new(BTreeSet::new());
    if SAID
        .lock()
        .is_ok_and(|mut said| said.insert(stem.to_string()))
    {
        eprintln!(
            "sf-ui: the HD copy of {stem} is not the shipped sheet upscaled with its alpha; \
             drawing the shipped one"
        );
    }
}

/// Nanoseconds the HD sheet path spent in each step (lookup+read, KTX2 inflate and block
/// decode, the coverage check) and the HD texels it decoded (the load's profile line).
static HD_NS: [AtomicU64; 4] = [const { AtomicU64::new(0) }; 4];

/// `(read ms, decode ms, check ms, megatexels)` so far.
pub fn hd_sheet_cost() -> (f64, f64, f64, f64) {
    let at = |i: usize| HD_NS.get(i).map_or(0, |a| a.load(Ordering::Relaxed)) as f64;
    (at(0) / 1.0e6, at(1) / 1.0e6, at(2) / 1.0e6, at(3) / 1.0e6)
}

fn hd_lap(i: usize, value: u64) {
    if let Some(a) = HD_NS.get(i) {
        a.fetch_add(value, Ordering::Relaxed);
    }
}

/// `(served, refused)`: [`AssetLoader::skin_texture`]'s HD answers so far.
pub fn hd_sheet_counts() -> (u64, u64) {
    (
        HD_SHEETS_SERVED.load(Ordering::Relaxed),
        HD_SHEETS_REFUSED.load(Ordering::Relaxed),
    )
}

/// An alpha difference past this is a wrong texel, not filtering ...
const HD_ALPHA_STEP: u32 = 48;
/// ... and an HD sheet with more than this share (per thousand) of wrong texels is refused.
const HD_ALPHA_WRONG_PER_MILLE: u64 = 20;

/// Whether `hd` is `original` upscaled by a whole factor with its coverage kept: the same
/// factor on both axes, and each original texel's alpha the mean of its `k x k` block, up to
/// [`HD_ALPHA_STEP`] on all but [`HD_ALPHA_WRONG_PER_MILLE`] of the texels. The UI's
/// see-through panels live in the alpha: an upscale that cut it to a 1-bit mask would draw
/// them solid or not at all. A sheet is refused at the first texel past the limit: the rest cannot
/// change the answer (PERF-01-R27-perf207-3).
pub fn hd_sheet_matches(original: &Texture, hd: &Texture) -> bool {
    let (w, h) = (original.width, original.height);
    let k = hd.width / w.max(1);
    if k < 2 || w.checked_mul(k) != Some(hd.width) || h.checked_mul(k) != Some(hd.height) {
        return false;
    }
    let allowed = u64::from(w) * u64::from(h) * HD_ALPHA_WRONG_PER_MILLE;
    let mut wrong = 0u64;
    for y in 0..h {
        for x in 0..w {
            let mut sum = 0u32;
            for dy in 0..k {
                for dx in 0..k {
                    sum += u32::from(hd.texel(x * k + dx, y * k + dy)[3]);
                }
            }
            if (sum / (k * k)).abs_diff(u32::from(original.texel(x, y)[3])) > HD_ALPHA_STEP {
                wrong += 1;
                if wrong * 1000 > allowed {
                    return false;
                }
            }
        }
    }
    true
}

/// An unpacked tree on disk (`SPELLFORCE_CORPUS`, or a loose install directory).
#[derive(Clone, Debug)]
pub struct DirSource {
    root: PathBuf,
}

impl DirSource {
    pub fn new(root: impl Into<PathBuf>) -> Self {
        Self { root: root.into() }
    }
}

impl AssetSource for DirSource {
    fn read(&self, path: &str) -> Option<Vec<u8>> {
        // The sheet is asked for by its lower-case stem; the tree may spell it otherwise
        // (`texture/UI_x.tga`), which only a case-sensitive file system refuses to answer.
        sf_io::casefs::read(&self.root, path)
    }
}

/// A source that falls back to language folders for the files of one name family (ours, LANG-01):
/// the font sheets of a language depot live in `<install>\languages\<tag>\texture\` when the
/// install itself does not carry them. The primary source answers first; a path whose file name
/// does not start with `only` is never read from the folders.
pub struct OverlaySource<S> {
    primary: S,
    folders: Vec<PathBuf>,
    only: &'static str,
}

impl<S> OverlaySource<S> {
    /// `primary` first, then each of `folders` in order, for files named `only*`.
    pub fn new(primary: S, folders: Vec<PathBuf>, only: &'static str) -> Self {
        Self {
            primary,
            folders,
            only,
        }
    }
}

impl<S: AssetSource> AssetSource for OverlaySource<S> {
    fn read(&self, path: &str) -> Option<Vec<u8>> {
        if let Some(bytes) = self.primary.read(path) {
            return Some(bytes);
        }
        let name = path.rsplit('/').next().unwrap_or(path);
        if !name.starts_with(self.only) {
            return None;
        }
        self.folders
            .iter()
            .find_map(|folder| DirSource::new(folder).read(path))
    }

    fn overridden(&self, path: &str) -> bool {
        self.primary.overridden(path)
    }

    fn copies(&self, path: &str) -> Vec<Vec<u8>> {
        let copies = self.primary.copies(path);
        if copies.is_empty() {
            self.read(path).into_iter().collect()
        } else {
            copies
        }
    }
}

/// A source whose **loose folder** answers first for files of one name family, then its primary
/// tree (`LooseOver::new(corpus, install, "font_fonttable_")`).
///
/// The engine reads the installation's loose file before its paks, and the unpacked corpus a
/// scenario run reads is a pak extraction: where the retail installation ships a loose copy of a
/// font sheet that differs from the archived one, the corpus holds only the archived sheet. The
/// 14 px face is such a sheet (its loose copy carries the marker circles in cells 0x8A / 0x8B
/// and none of the archived digit slip). The primary source answers every other path.
pub struct LooseOver<S> {
    primary: S,
    folder: PathBuf,
    only: &'static str,
}

impl<S: AssetSource> LooseOver<S> {
    /// `folder` first for files named `only*` when it holds them, else `primary`.
    pub fn new(primary: S, folder: impl Into<PathBuf>, only: &'static str) -> Self {
        Self {
            primary,
            folder: folder.into(),
            only,
        }
    }
}

impl<S: AssetSource> AssetSource for LooseOver<S> {
    fn read(&self, path: &str) -> Option<Vec<u8>> {
        let name = path.rsplit('/').next().unwrap_or(path);
        if name.starts_with(self.only) {
            if let Some(bytes) = DirSource::new(&self.folder).read(path) {
                return Some(bytes);
            }
        }
        self.primary.read(path)
    }

    fn overridden(&self, path: &str) -> bool {
        self.primary.overridden(path)
    }

    fn copies(&self, path: &str) -> Vec<Vec<u8>> {
        let copies = self.primary.copies(path);
        if copies.is_empty() {
            self.read(path).into_iter().collect()
        } else {
            copies
        }
    }
}

/// The game's mounted archives: the virtual path is the same relative path.
impl AssetSource for Vfs {
    fn read(&self, path: &str) -> Option<Vec<u8>> {
        self.read_virtual(path).ok()
    }
}

/// One decoded texture: RGBA8, row 0 on top.
#[derive(Clone, Debug)]
pub struct Texture {
    width: u32,
    height: u32,
    rgba: Pixels,
    /// For an HD sheet ([`AssetLoader::skin_texture`]), its texels per shipped texel along
    /// each axis (2 or more); 0 for the art as it ships.
    upscale: u32,
}

impl PartialEq for Texture {
    fn eq(&self, other: &Self) -> bool {
        self.width == other.width
            && self.height == other.height
            && self.upscale == other.upscale
            && self.rgba() == other.rgba()
    }
}

impl Eq for Texture {}

/// How a texture holds its texels (UI-MEM-01): as they are, or compressed in bands of rows that
/// are inflated by the first read of a texel in them.
#[derive(Clone, Debug)]
enum Pixels {
    Raw(RawPixels),
    Banded(Banded),
}

/// Texels as they are, counted while they live ([`texture_bytes`]).
#[derive(Debug)]
struct RawPixels(Vec<u8>);

impl RawPixels {
    fn new(v: Vec<u8>) -> Self {
        BAND_STATS[5].fetch_add(v.len() as u64, Ordering::Relaxed);
        Self(v)
    }
}

impl Clone for RawPixels {
    fn clone(&self) -> Self {
        Self::new(self.0.clone())
    }
}

impl Drop for RawPixels {
    fn drop(&mut self) {
        BAND_STATS[5].fetch_sub(self.0.len() as u64, Ordering::Relaxed);
    }
}

/// The smallest texture ([`Texture::packed`]) worth holding compressed, in RGBA8 bytes.
const PACK_MIN_BYTES: usize = 32 * 1024;
/// About this many RGBA8 bytes in a band: a window's quads span a part of a sheet, and only the
/// bands they sample are ever inflated.
const BAND_BYTES: usize = 1 << 20;
/// The zstd level of a band: the sheets are mostly flat colour and transparency, level 1 is
/// several hundred MB/s a thread and already a multiple smaller.
const BAND_ZSTD_LEVEL: i32 = 1;

/// Bands counted in the process: (inflated, inflate ns, texels' RGBA8 bytes of all packed
/// textures, bytes they hold packed).
static BAND_STATS: [AtomicU64; 7] = [const { AtomicU64::new(0) }; 7];

/// The bytes the interface's textures hold now: `(raw texels, compressed plus inflated bands)`,
/// in MiB.
pub fn texture_bytes() -> (f64, f64) {
    let at = |i: usize| BAND_STATS.get(i).map_or(0, |a| a.load(Ordering::Relaxed));
    (at(5) as f64 / 1_048_576.0, at(6) as f64 / 1_048_576.0)
}

/// `(bands inflated, ms spent inflating, MiB packed textures would take as RGBA8, MiB they hold
/// compressed)` since the process started (the load's profile line).
pub fn band_stats() -> (u64, f64, f64, f64, f64) {
    let at = |i: usize| BAND_STATS.get(i).map_or(0, |a| a.load(Ordering::Relaxed));
    (
        at(0),
        at(1) as f64 / 1.0e6,
        at(2) as f64 / 1_048_576.0,
        at(3) as f64 / 1_048_576.0,
        at(4) as f64 / 1_048_576.0,
    )
}

/// A texture's texels as compressed bands of whole rows. Clones of a texture share the bands.
#[derive(Clone)]
struct Banded(Arc<BandedShared>);

struct BandedShared {
    rows_per_band: u32,
    bands: Vec<Band>,
}

struct Band {
    /// A number of its own, for [`LAST_BAND`].
    id: u64,
    packed: Box<[u8]>,
    /// The band's RGBA8 while somebody reads it: inflated by the first reader, dropped by
    /// [`trim_bands`] once nobody has for a while.
    live: std::sync::RwLock<Option<Arc<[u8]>>>,
    /// The last time (ms since the first band was made) a reader asked for the band.
    stamp: AtomicU64,
}

/// Every banded texture alive, for [`trim_bands`].
static REGISTRY: Mutex<Vec<Weak<BandedShared>>> = Mutex::new(Vec::new());
static NEXT_BAND: AtomicU64 = AtomicU64::new(1);

fn clock_ms() -> u64 {
    static START: std::sync::OnceLock<std::time::Instant> = std::sync::OnceLock::new();
    START
        .get_or_init(std::time::Instant::now)
        .elapsed()
        .as_millis() as u64
}

thread_local! {
    /// The band this thread read last: a draw reads texels row by row, and the next texel is
    /// nearly always in the same band, so it costs no lock.
    static LAST_BAND: std::cell::RefCell<Option<(u64, Arc<[u8]>)>> =
        const { std::cell::RefCell::new(None) };
}

impl Band {
    /// The band's RGBA8 (`want` bytes), inflated now if it is not live.
    fn data(&self, want: usize) -> Arc<[u8]> {
        self.stamp.store(clock_ms(), Ordering::Relaxed);
        if let Ok(live) = self.live.read() {
            if let Some(data) = live.as_ref() {
                return Arc::clone(data);
            }
        }
        let mut live = self
            .live
            .write()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        if let Some(data) = live.as_ref() {
            return Arc::clone(data);
        }
        let clock = std::time::Instant::now();
        let mut out = zstd::bulk::decompress(&self.packed, want).unwrap_or_default();
        out.resize(want, 0);
        let data: Arc<[u8]> = out.into();
        BAND_STATS[0].fetch_add(1, Ordering::Relaxed);
        BAND_STATS[4].fetch_add(want as u64, Ordering::Relaxed);
        BAND_STATS[6].fetch_add(want as u64, Ordering::Relaxed);
        BAND_STATS[1].fetch_add(clock.elapsed().as_nanos() as u64, Ordering::Relaxed);
        *live = Some(Arc::clone(&data));
        data
    }

    /// Let go of the inflated texels when nobody asked since `before`; true when it did.
    fn evict(&self, before: u64) -> bool {
        if self.stamp.load(Ordering::Relaxed) >= before {
            return false;
        }
        let Ok(mut live) = self.live.try_write() else {
            return false;
        };
        match live.take() {
            Some(data) => {
                BAND_STATS[6].fetch_sub(data.len() as u64, Ordering::Relaxed);
                true
            }
            None => false,
        }
    }

    fn held(&self) -> u64 {
        let live = self
            .live
            .read()
            .ok()
            .and_then(|l| l.as_ref().map(|d| d.len()))
            .unwrap_or(0);
        (self.packed.len() + live) as u64
    }
}

impl Drop for Band {
    fn drop(&mut self) {
        BAND_STATS[6].fetch_sub(self.held(), Ordering::Relaxed);
    }
}

/// How long a band's texels stay inflated after the last read.
const BAND_IDLE_MS: u64 = 4_000;

/// Drop the inflated texels of every band nobody has read for a few seconds (UI-MEM-02): a
/// finished window's art is drawn from its kept grids, and the sheet behind it is inflated again
/// only if a resize or a new window asks. Cheap when called every frame: it looks at the clock
/// first and works about once a second.
pub fn trim_bands() {
    static LAST: AtomicU64 = AtomicU64::new(0);
    let now = clock_ms();
    let last = LAST.load(Ordering::Relaxed);
    if now < last + 1_000
        || LAST
            .compare_exchange(last, now, Ordering::Relaxed, Ordering::Relaxed)
            .is_err()
    {
        return;
    }
    let Some(before) = now.checked_sub(BAND_IDLE_MS) else {
        return;
    };
    let Ok(mut registry) = REGISTRY.lock() else {
        return;
    };
    registry.retain(|w| match w.upgrade() {
        Some(shared) => {
            for band in &shared.bands {
                band.evict(before);
            }
            true
        }
        None => false,
    });
}

impl std::fmt::Debug for Banded {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(
            f,
            "Banded({} bands of {} rows)",
            self.0.bands.len(),
            self.0.rows_per_band
        )
    }
}

impl Banded {
    /// `rgba` (`width` x `height` texels) in bands, or `None` when it does not shrink enough to
    /// be worth the inflate on use.
    fn pack(width: u32, height: u32, rgba: &[u8]) -> Option<Banded> {
        let row_bytes = (width as usize).checked_mul(4)?.max(1);
        let rows_per_band = (BAND_BYTES / row_bytes).clamp(1, height.max(1) as usize);
        let chunks: Vec<&[u8]> = rgba.chunks(rows_per_band * row_bytes).collect();
        let compress = |chunk: &&[u8]| zstd::bulk::compress(chunk, BAND_ZSTD_LEVEL).ok();
        let threads = if chunks.len() >= 8 {
            std::thread::available_parallelism()
                .map_or(1, std::num::NonZeroUsize::get)
                .min(4)
        } else {
            1
        };
        let packed: Vec<Option<Vec<u8>>> = if threads == 1 {
            chunks.iter().map(compress).collect()
        } else {
            let per = chunks.len().div_ceil(threads);
            std::thread::scope(|scope| {
                let jobs: Vec<_> = chunks
                    .chunks(per)
                    .map(|part| scope.spawn(move || part.iter().map(compress).collect::<Vec<_>>()))
                    .collect();
                jobs.into_iter()
                    .flat_map(|job| job.join().unwrap_or_default())
                    .collect()
            })
        };
        let held: Option<usize> = packed
            .iter()
            .map(|p| p.as_ref().map(Vec::len))
            .sum::<Option<usize>>();
        let held = held?;
        // Less than a third saved: keep the texels as they are.
        if held * 3 > rgba.len() * 2 {
            return None;
        }
        let stamp = clock_ms();
        let bands: Vec<Band> = packed
            .into_iter()
            .flatten()
            .map(|p| Band {
                id: NEXT_BAND.fetch_add(1, Ordering::Relaxed),
                packed: p.into_boxed_slice(),
                live: std::sync::RwLock::new(None),
                stamp: AtomicU64::new(stamp),
            })
            .collect();
        BAND_STATS[2].fetch_add(rgba.len() as u64, Ordering::Relaxed);
        BAND_STATS[3].fetch_add(held as u64, Ordering::Relaxed);
        BAND_STATS[6].fetch_add(held as u64, Ordering::Relaxed);
        let shared = Arc::new(BandedShared {
            rows_per_band: rows_per_band as u32,
            bands,
        });
        if let Ok(mut registry) = REGISTRY.lock() {
            registry.push(Arc::downgrade(&shared));
        }
        Some(Banded(shared))
    }

    /// The RGBA8 of the band that holds row `y` and the first row of that band.
    fn band_of(&self, y: u32, width: u32, height: u32) -> Option<(Arc<[u8]>, u32)> {
        let rows = self.0.rows_per_band.max(1);
        let index = (y / rows) as usize;
        let band = self.0.bands.get(index)?;
        let first = index as u32 * rows;
        let want = rows.min(height.saturating_sub(first)) as usize * width as usize * 4;
        Some((band.data(want), first))
    }

    /// Let go of every inflated band (the tests, and a texture that is done being read).
    fn evict_all(&self) {
        for band in &self.0.bands {
            band.evict(u64::MAX);
        }
    }

    /// One texel; consecutive reads in one band take no lock.
    fn texel(&self, x: usize, y: u32, width: u32, height: u32) -> [u8; 4] {
        let rows = self.0.rows_per_band.max(1);
        let index = (y / rows) as usize;
        let Some(band) = self.0.bands.get(index) else {
            return [0, 0, 0, 0];
        };
        let first = index as u32 * rows;
        let at = ((y - first) as usize * width as usize + x) * 4;
        let read = |data: &[u8]| match data.get(at..at + 4) {
            Some([r, g, b, a]) => [*r, *g, *b, *a],
            _ => [0, 0, 0, 0],
        };
        LAST_BAND
            .try_with(|last| {
                let Ok(mut last) = last.try_borrow_mut() else {
                    return None;
                };
                if let Some((id, data)) = last.as_ref() {
                    if *id == band.id {
                        return Some(read(data));
                    }
                }
                let want = rows.min(height.saturating_sub(first)) as usize * width as usize * 4;
                let data = band.data(want);
                let texel = read(&data);
                *last = Some((band.id, data));
                Some(texel)
            })
            .ok()
            .flatten()
            .unwrap_or_else(|| {
                let want = rows.min(height.saturating_sub(first)) as usize * width as usize * 4;
                read(&band.data(want))
            })
    }
}

impl Texture {
    /// A texture from decoded RGBA8; `None` when the buffer is not `width * height * 4`.
    pub fn from_rgba(width: u32, height: u32, rgba: Vec<u8>) -> Option<Self> {
        let want = (width as usize)
            .checked_mul(height as usize)
            .and_then(|n| n.checked_mul(4))?;
        (want == rgba.len() && width > 0 && height > 0).then_some(Self {
            width,
            height,
            rgba: Pixels::Raw(RawPixels::new(rgba)),
            upscale: 0,
        })
    }

    /// The same texture holding its texels compressed, inflated band by band by the first read
    /// of each (UI-MEM-01). The texels read are the same ones. A small texture, or one that does
    /// not shrink, stays as it is. Reading **every** texel (a check over the whole sheet) is
    /// done before this, or it inflates every band.
    #[must_use]
    pub(crate) fn packed(mut self) -> Self {
        if let Pixels::Raw(RawPixels(rgba)) = &self.rgba {
            if rgba.len() >= PACK_MIN_BYTES {
                if let Some(banded) = Banded::pack(self.width, self.height, rgba) {
                    self.rgba = Pixels::Banded(banded);
                }
            }
        }
        self
    }

    /// Let go of the inflated bands of this texture (they inflate again when read).
    pub fn release_bands(&self) {
        if let Pixels::Banded(b) = &self.rgba {
            b.evict_all();
        }
    }

    /// The bytes this texture holds now: the raw texels, or the compressed bands plus the bands
    /// inflated so far.
    pub fn resident_bytes(&self) -> usize {
        match &self.rgba {
            Pixels::Raw(v) => v.0.len(),
            Pixels::Banded(b) => b.0.bands.iter().map(|band| band.held() as usize).sum(),
        }
    }

    /// Whether the texels are an HD sheet's: a skin then filters even a 1:1 draw, which would
    /// otherwise skip every other texel.
    pub fn is_upscale(&self) -> bool {
        self.upscale > 1
    }

    /// An HD sheet's texels per shipped texel along each axis; 1 for the art as it ships.
    pub fn upscale_factor(&self) -> u32 {
        self.upscale.max(1)
    }

    /// The same texture marked as (part of) an HD sheet.
    #[must_use]
    pub(crate) fn upscaled(mut self, factor: u32) -> Self {
        self.upscale = factor;
        self
    }

    pub fn width(&self) -> u32 {
        self.width
    }

    pub fn height(&self) -> u32 {
        self.height
    }

    /// The decoded RGBA8 bytes, row 0 on top (a compressed texture inflates all of them into a
    /// copy: a caller that needs a few texels reads [`Texture::texel`]).
    pub fn rgba(&self) -> std::borrow::Cow<'_, [u8]> {
        match &self.rgba {
            Pixels::Raw(v) => std::borrow::Cow::Borrowed(v.0.as_slice()),
            Pixels::Banded(b) => {
                let mut out = Vec::with_capacity(self.width as usize * self.height as usize * 4);
                let mut y = 0;
                while let Some((band, first)) = b.band_of(y, self.width, self.height) {
                    out.extend_from_slice(&band);
                    y = first + b.0.rows_per_band;
                }
                std::borrow::Cow::Owned(out)
            }
        }
    }

    /// The texel at integer coordinates (clamped to the edge).
    pub fn texel(&self, x: u32, y: u32) -> [u8; 4] {
        let x = x.min(self.width.saturating_sub(1)) as usize;
        let y = y.min(self.height.saturating_sub(1));
        let data = match &self.rgba {
            Pixels::Raw(v) => v.0.as_slice(),
            Pixels::Banded(b) => return b.texel(x, y, self.width, self.height),
        };
        let at = (y as usize * self.width as usize + x) * 4;
        match data.get(at..at + 4) {
            Some([r, g, b, a]) => [*r, *g, *b, *a],
            _ => [0, 0, 0, 0],
        }
    }

    /// Nearest sample at UV coordinates. `v` is measured from the **bottom** of the picture
    /// (`UI-01-03`), `u` from the left; both clamp to the edge.
    pub fn sample(&self, u: f32, v: f32) -> [u8; 4] {
        let x = (u * self.width as f32).floor().max(0.0) as u32;
        let y = ((1.0 - v) * self.height as f32).floor().max(0.0) as u32;
        self.texel(x, y)
    }

    /// Bilinear sample at the same UV convention as [`Texture::sample`], blending
    /// premultiplied colour so transparent texels do not bleed their (black) colour in.
    /// Used when a skin is magnified (widescreen layouts stretch the 1024x768 art).
    ///
    /// Implemented over [`Texture::sample_row`] and [`Texture::sample_row_linear`]: the row
    /// state (everything about `v`) is shared by every `u` on the row, so a row-spanning draw
    /// prepares it once and samples each column from it, and the two paths stay identical by
    /// construction.
    pub fn sample_linear(&self, u: f32, v: f32) -> [u8; 4] {
        self.sample_row_linear(&self.sample_row(v), u)
    }

    /// The average of four bilinear taps half a texel around `(u, v)` — one filtering step
    /// further than [`Texture::sample_linear`]. The original draws its UI meshes through a
    /// filter that homogenises the block-compressed alpha dithers of the container fills (the
    /// top bar's slots are black at alpha 238/255 in `ui_cnt16`, dithered at a one-texel pitch;
    /// the owner's round-47 finding: the original shows a homogeneous translucent black there,
    /// ours showed the dot grid a single bilinear tap keeps). Used when a skin is resampled.
    pub fn sample_area(&self, u: f32, v: f32) -> [u8; 4] {
        self.sample_area_taps(&self.area_column(u), &self.area_row(v))
    }

    /// The column half of an area sample at `u` ([`Texture::sample_area`]): the bilinear
    /// column state of its two taps, half a texel left and right. Everything about `u` that
    /// does not depend on `v`, so a grid prepares it once per column (perf-r68).
    pub fn area_column(&self, u: f32) -> AreaAxis {
        let dx = 0.5 / self.width as f32;
        [self.column_tap(u + -dx), self.column_tap(u + dx)]
    }

    /// The row half of an area sample at `v`: the bilinear row state of its two taps, half a
    /// texel below and above ([`Texture::area_column`]).
    pub fn area_row(&self, v: f32) -> AreaAxis {
        let dy = 0.5 / self.height as f32;
        let tap = |v: f32| {
            let row = self.sample_row(v);
            AxisTap {
                lo: row.y0,
                hi: row.y1,
                t: row.ty,
            }
        };
        [tap(v + -dy), tap(v + dy)]
    }

    /// [`Texture::sample_area`] from its prepared column and row states: the same four taps in
    /// the same order, so the texel is the same.
    pub fn sample_area_taps(&self, columns: &AreaAxis, rows: &AreaAxis) -> [u8; 4] {
        let [left, right] = *columns;
        let [low, high] = *rows;
        let mut acc = [0.0f32; 4];
        for (column, row) in [(left, low), (right, low), (left, high), (right, high)] {
            let px = self.bilinear(column, row);
            let a = unit_alpha(px[3]);
            acc[0] += f32::from(px[0]) * a;
            acc[1] += f32::from(px[1]) * a;
            acc[2] += f32::from(px[2]) * a;
            acc[3] += a;
        }
        if acc[3] <= 0.0 {
            return [0, 0, 0, 0];
        }
        let q = |c: f32| (c / acc[3]).round().clamp(0.0, 255.0) as u8;
        [
            q(acc[0]),
            q(acc[1]),
            q(acc[2]),
            (acc[3] * 255.0 / 4.0).round().clamp(0.0, 255.0) as u8,
        ]
    }

    /// The row state of a bilinear sample: the two source rows and the fraction between them.
    /// Everything about `v` that does not depend on `u`.
    pub fn sample_row(&self, v: f32) -> SampleRow {
        let fy = (1.0 - v) * self.height as f32 - 0.5;
        let y0 = fy.floor();
        let ty = fy - y0;
        SampleRow {
            y0: (y0 as u32).min(self.height.saturating_sub(1)),
            y1: ((y0 + 1.0) as u32).min(self.height.saturating_sub(1)),
            ty,
        }
    }

    /// The bilinear texel at `u` on a row prepared by [`Texture::sample_row`] — the same result
    /// as [`Texture::sample_linear`] at the same `(u, v)`.
    pub fn sample_row_linear(&self, row: &SampleRow, u: f32) -> [u8; 4] {
        self.bilinear(
            self.column_tap(u),
            AxisTap {
                lo: row.y0,
                hi: row.y1,
                t: row.ty,
            },
        )
    }

    /// The column state of a bilinear sample at `u`: the two clamped source columns and the
    /// fraction between them.
    fn column_tap(&self, u: f32) -> AxisTap {
        let fx = u * self.width as f32 - 0.5;
        let x0 = fx.floor();
        let last = self.width.saturating_sub(1);
        AxisTap {
            lo: ((x0 + 0.0).max(0.0) as u32).min(last),
            hi: ((x0 + 1.0).max(0.0) as u32).min(last),
            t: fx - x0,
        }
    }

    /// The bilinear texel between the prepared column and row states, blending premultiplied
    /// colour ([`Texture::sample_linear`]).
    fn bilinear(&self, column: AxisTap, row: AxisTap) -> [u8; 4] {
        let (tx, ty) = (column.t, row.t);
        let corners = [
            (self.texel(column.lo, row.lo), (1.0 - tx) * (1.0 - ty)),
            (self.texel(column.hi, row.lo), tx * (1.0 - ty)),
            (self.texel(column.lo, row.hi), (1.0 - tx) * ty),
            (self.texel(column.hi, row.hi), tx * ty),
        ];
        let mut acc = [0.0f32; 4];
        for (px, w) in corners {
            let a = unit_alpha(px[3]);
            acc[0] += f32::from(px[0]) * a * w;
            acc[1] += f32::from(px[1]) * a * w;
            acc[2] += f32::from(px[2]) * a * w;
            acc[3] += a * w;
        }
        if acc[3] <= 0.0 {
            return [0, 0, 0, 0];
        }
        let q = |c: f32| (c / acc[3]).round().clamp(0.0, 255.0) as u8;
        [
            q(acc[0]),
            q(acc[1]),
            q(acc[2]),
            (acc[3] * 255.0).round().clamp(0.0, 255.0) as u8,
        ]
    }
}

/// The row state of a bilinear sample: the two clamped source rows and the fraction between
/// them. Prepared once per row of a draw; the columns of that row sample from it.
#[derive(Clone, Copy, Debug)]
pub struct SampleRow {
    /// The upper source row (clamped to the texture's height).
    pub y0: u32,
    /// The lower source row (clamped to the texture's height).
    pub y1: u32,
    /// The fraction from the upper to the lower row.
    pub ty: f32,
}

/// One axis of a bilinear tap: the two clamped source texels on that axis (columns or rows)
/// and the fraction from the first to the second.
#[derive(Clone, Copy, Debug)]
pub struct AxisTap {
    lo: u32,
    hi: u32,
    t: f32,
}

/// The two taps of an area sample on one axis, half a texel before and after
/// ([`Texture::area_column`], [`Texture::area_row`]).
pub type AreaAxis = [AxisTap; 2];

/// `alpha / 255` as the samplers compute it, read from a table: the same `f32` values (each entry
/// is that division), without a division per corner of every tap (perf-r68).
#[inline]
fn unit_alpha(alpha: u8) -> f32 {
    // A const block cannot iterate: the index runs over 0..256, the table's own length.
    #[allow(clippy::indexing_slicing)]
    const TABLE: [f32; 256] = {
        let mut table = [0.0f32; 256];
        let mut i = 0;
        while i < 256 {
            table[i] = i as f32 / 255.0;
            i += 1;
        }
        table
    };
    TABLE.get(usize::from(alpha)).copied().unwrap_or(1.0)
}

/// The paths a texture stem is probed at, in the engine's order.
pub fn texture_candidates(stem: &str) -> Vec<String> {
    let mut out = vec![format!("texture/{stem}.tga"), format!("texture/{stem}.dds")];
    for level in (0..=12u32).rev() {
        out.push(format!("texture/{stem}_l{level}.tga"));
        out.push(format!("texture/{stem}_l{level}.dds"));
    }
    out
}

/// The skin sheets of several loaders over **one** art source and HD setting: the load's HUD
/// builds its windows on several threads, and a quickload or a map change builds a new HUD while
/// the running game's is still up. Each sheet is decoded by the first loader that asks and held
/// once: the cache itself keeps nothing alive (it holds a [`Weak`]), so a sheet lives exactly as
/// long as some screen draws from it, and the memory is what the screens hold.
#[derive(Clone, Default)]
pub struct SheetCache {
    cells: Arc<Mutex<HashMap<String, SheetCell>>>,
}

/// One sheet. The lock is held while it is decoded, so another loader asking for it waits.
type SheetCell = Arc<Mutex<SheetSlot>>;

/// What the cache knows of one sheet.
#[derive(Default)]
enum SheetSlot {
    /// Not asked yet.
    #[default]
    Unknown,
    /// No such sheet.
    Missing,
    /// Decoded; gone once no screen holds it.
    Held(Weak<Texture>),
}

impl SheetCache {
    fn cell(&self, stem: &str) -> Option<SheetCell> {
        let mut cells = self.cells.lock().ok()?;
        Some(Arc::clone(cells.entry(stem.to_string()).or_default()))
    }
}

/// Another set of art behind the same screens: a theme gives the skin drawn for an art name,
/// so a caller with its own pictures (not SpellForce 1's `.msb` meshes) reuses the screens
/// unchanged. [`Skin::load`] asks it before it reads the mesh.
pub trait SkinTheme {
    /// The skin for the art name `name`, spelled as the screen passes it to [`Skin::load`]
    /// (with or without `.msb`), or `None` to read the mesh of that name from the loader's
    /// source. `loader` serves the textures the skin is built from; a theme that wants the
    /// mesh's own skin takes it with [`AssetLoader::mesh`] and [`Skin::from_document`], because
    /// [`Skin::load`] of the same name would ask the theme again.
    fn skin(&self, loader: &mut AssetLoader, name: &str) -> Option<Skin>;
}

/// Reads and caches the UI's meshes and textures.
pub struct AssetLoader {
    source: Box<dyn AssetSource>,
    textures: HashMap<String, Option<Arc<Texture>>>,
    hd: Option<HdSheets>,
    skins: HashMap<String, Option<Arc<Texture>>>,
    shared: Option<SheetCache>,
    theme: Option<Rc<dyn SkinTheme>>,
}

impl AssetLoader {
    pub fn new(source: impl AssetSource + 'static) -> Self {
        Self {
            source: Box::new(source),
            textures: HashMap::new(),
            hd: None,
            skins: HashMap::new(),
            shared: None,
            theme: None,
        }
    }

    /// The same loader with `theme` answering [`Skin::load`] first. Without one (the default)
    /// every skin is the mesh of its name.
    #[must_use]
    pub fn with_theme(mut self, theme: Rc<dyn SkinTheme>) -> Self {
        self.theme = Some(theme);
        self
    }

    /// The theme [`Skin::load`] asks, if there is one.
    pub fn theme(&self) -> Option<Rc<dyn SkinTheme>> {
        self.theme.clone()
    }

    /// The same loader taking its skin sheets from `cache`.
    #[must_use]
    pub fn with_sheet_cache(mut self, cache: SheetCache) -> Self {
        self.shared = Some(cache);
        self.skins.clear();
        self
    }

    /// The same loader with the upscaled UI sheets behind its skin quads.
    #[must_use]
    pub fn with_hd_sheets(mut self, hd: HdSheets) -> Self {
        self.hd = Some(hd);
        self.skins.clear();
        self
    }

    /// The texture a **skin quad** draws (ours, ASSETS-02-1): the HD copy of a
    /// `ui_` sheet when there is one that [`hd_sheet_matches`] the shipped file, else
    /// [`AssetLoader::texture`]. A quad samples by uv, so a larger sheet draws in the same
    /// place; everything that reads fixed texels (the masks, the fonts) stays on `texture`.
    pub fn skin_texture(&mut self, stem: &str) -> Option<Arc<Texture>> {
        if let Some(hit) = self.skins.get(stem) {
            return hit.clone();
        }
        let cell = self.shared.as_ref().and_then(|cache| cache.cell(stem));
        let found = match cell.as_ref().and_then(|cell| cell.lock().ok()) {
            Some(mut slot) => match &*slot {
                SheetSlot::Missing => None,
                SheetSlot::Held(weak) if weak.strong_count() > 0 => weak.upgrade(),
                _ => {
                    let found = self.load_skin(stem);
                    *slot = found
                        .as_ref()
                        .map_or(SheetSlot::Missing, |t| SheetSlot::Held(Arc::downgrade(t)));
                    found
                }
            },
            None => self.load_skin(stem),
        };
        self.skins.insert(stem.to_string(), found.clone());
        found
    }

    fn load_skin(&mut self, stem: &str) -> Option<Arc<Texture>> {
        let original = self.texture(stem);
        original
            .as_deref()
            .and_then(|original| self.hd_sheet(stem, original))
            .map(Arc::new)
            .or(original)
    }

    fn hd_sheet(&self, stem: &str, original: &Texture) -> Option<Texture> {
        let provider = self.hd.as_ref()?;
        let stem = stem.to_ascii_lowercase();
        if !stem.starts_with("ui_") {
            return None;
        }
        let candidates = texture_candidates(&stem);
        if candidates.iter().any(|p| self.source.overridden(p)) {
            return None;
        }
        let clock = std::time::Instant::now();
        let bytes = provider(&stem)?;
        // The HD copy keeps its source file's row order: a `.dds` is flipped like the shipped
        // one ([`flip_rows`]), a `.tga` is not.
        let dds = candidates
            .iter()
            .find(|p| self.source.read(p).is_some())
            .is_some_and(|p| p.ends_with(".dds"));
        hd_lap(0, clock.elapsed().as_nanos() as u64);
        let clock = std::time::Instant::now();
        let decoded = sf_image::ktx2::Ktx2Image::parse_mip0(&bytes)
            .ok()
            .and_then(|k| k.into_block_image().decode_mip0().ok())
            .and_then(|image| {
                let pixels = if dds {
                    flip_rows(&image.pixels, image.width, image.height)
                } else {
                    image.pixels
                };
                Texture::from_rgba(image.width, image.height, pixels)
            });
        hd_lap(1, clock.elapsed().as_nanos() as u64);
        hd_lap(
            3,
            decoded
                .as_ref()
                .map_or(0, |t| u64::from(t.width) * u64::from(t.height)),
        );
        let clock = std::time::Instant::now();
        let matched = decoded.filter(|hd| hd_sheet_matches(original, hd));
        hd_lap(2, clock.elapsed().as_nanos() as u64);
        // Held compressed from here on (UI-MEM-01): the coverage check above read every texel.
        let hd = matched.map(|hd| {
            let factor = hd.width / original.width.max(1);
            hd.upscaled(factor).packed()
        });
        if hd.is_none() {
            note_refused(&stem);
        }
        let count = if hd.is_some() {
            &HD_SHEETS_SERVED
        } else {
            &HD_SHEETS_REFUSED
        };
        count.fetch_add(1, Ordering::Relaxed);
        hd
    }

    /// The raw bytes of a relative path.
    pub fn read(&self, path: &str) -> Option<Vec<u8>> {
        self.source.read(path)
    }

    /// Every layer's copy of a relative path, the winning one first ([`AssetSource::copies`]).
    pub fn copies(&self, path: &str) -> Vec<Vec<u8>> {
        self.source.copies(path)
    }

    /// A `.msb` mesh by name (`ui_mainmenu_bg_sf1`, with or without the extension).
    pub fn mesh(&self, name: &str) -> R<MsbDocument> {
        let file = if name.to_ascii_lowercase().ends_with(".msb") {
            name.to_string()
        } else {
            format!("{name}.msb")
        };
        let bytes = self
            .source
            .read(&format!("mesh/{file}"))
            .ok_or_else(|| err(ErrorKind::Io, format!("ui mesh not found: mesh/{file}")))?;
        MsbDocument::parse(&bytes)
    }

    /// A texture by stem, decoded once. `None` when no probe path exists or the bytes do not
    /// decode.
    pub fn texture(&mut self, stem: &str) -> Option<Arc<Texture>> {
        if let Some(hit) = self.textures.get(stem) {
            return hit.clone();
        }
        let found = texture_candidates(stem)
            .iter()
            .find_map(|path| {
                self.source
                    .read(path)
                    .map(|bytes| (path.ends_with(".dds"), bytes))
            })
            .and_then(|(dds, bytes)| {
                let image = sf_image::decode(&bytes).ok()?;
                let pixels = if dds {
                    flip_rows(&image.pixels, image.width, image.height)
                } else {
                    image.pixels
                };
                Texture::from_rgba(image.width, image.height, pixels)
            })
            .map(Arc::new);
        self.textures.insert(stem.to_string(), found.clone());
        found
    }
}

/// The rows of an RGBA8 image in reverse order.
///
/// The UI's `.dds` textures are authored bottom-up like its `.tga` files (`UI-01-03`), but the
/// DDS decoder returns the file's rows as stored while the TGA decoder returns display order.
/// Flipping the DDS rows puts both in display order, and [`Texture::sample`]'s `v` from the
/// bottom then holds for every skin. Measured on the HUD buttons: the monument button's mesh
/// UVs point at rows that are empty unless the DDS rows are read bottom-up.
fn flip_rows(pixels: &[u8], width: u32, height: u32) -> Vec<u8> {
    let row = (width as usize).saturating_mul(4);
    if row == 0 || pixels.len() != row.saturating_mul(height as usize) {
        return pixels.to_vec();
    }
    pixels.chunks_exact(row).rev().flatten().copied().collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A sheet like the UI's: flat panels, a gradient, see-through gaps.
    fn sheet(width: u32, height: u32) -> Texture {
        let mut rgba = Vec::with_capacity((width * height * 4) as usize);
        for y in 0..height {
            for x in 0..width {
                let panel = (x / 64 + y / 64) % 3 == 0;
                rgba.extend_from_slice(&if panel {
                    [(x % 251) as u8, (y % 241) as u8, 90, 255]
                } else {
                    [0, 0, 0, 0]
                });
            }
        }
        Texture::from_rgba(width, height, rgba).expect("sized")
    }

    #[test]
    fn a_packed_sheet_reads_the_same_texels_and_inflates_only_the_bands_it_reads() {
        let raw = sheet(1024, 1024);
        let packed = raw.clone().packed();
        assert!(
            matches!(packed.rgba, Pixels::Banded(_)),
            "the sheet is packed"
        );
        let before = packed.resident_bytes();
        assert!(before * 4 < raw.resident_bytes(), "{before} bytes held");
        // One texel in the top rows inflates one band.
        assert_eq!(packed.texel(70, 3), raw.texel(70, 3));
        let one = packed.resident_bytes();
        assert!(one > before && one < before + 2 * BAND_BYTES, "{one}");
        // Every texel, the clamped edge and the bilinear taps agree.
        for y in (0..1024).step_by(7) {
            for x in (0..1024).step_by(5) {
                assert_eq!(packed.texel(x, y), raw.texel(x, y));
            }
        }
        assert_eq!(packed.texel(5000, 5000), raw.texel(5000, 5000));
        assert_eq!(
            packed.sample_linear(0.31, 0.77),
            raw.sample_linear(0.31, 0.77)
        );
        assert_eq!(packed.sample_area(0.31, 0.77), raw.sample_area(0.31, 0.77));
        assert_eq!(packed.rgba(), raw.rgba());
        assert_eq!(packed, raw);
        // Released, it holds the compressed bands only and reads the same again.
        packed.release_bands();
        assert_eq!(packed.resident_bytes(), before);
        assert_eq!(packed.texel(70, 3), raw.texel(70, 3));
        assert_eq!(packed.texel(900, 1000), raw.texel(900, 1000));
    }

    /// What a packed sheet costs a draw: the same sampling over a sheet's region, raw and
    /// packed (cold: every band inflates once; warm: they are live). Prints the times.
    #[test]
    #[ignore = "bench: prints the cost of reading a packed sheet, about a second"]
    fn a_packed_sheet_costs_a_draw_little() {
        let raw = sheet(2048, 2048);
        let packed = raw.clone().packed();
        let run = |t: &Texture| {
            let clock = std::time::Instant::now();
            let mut sum = 0u64;
            for row in 0..1500u32 {
                let v = 1.0 - (row as f32 + 0.5) / 1500.0;
                let taps = t.area_row(v);
                for col in 0..1500u32 {
                    let u = (col as f32 + 0.5) / 1500.0;
                    let px = t.sample_area_taps(&t.area_column(u), &taps);
                    sum += u64::from(px[0]) + u64::from(px[3]);
                }
            }
            (clock.elapsed().as_secs_f64() * 1000.0, sum)
        };
        let (raw_ms, a) = run(&raw);
        let (cold_ms, b) = run(&packed);
        let (warm_ms, c) = run(&packed);
        assert_eq!((a, a), (b, c));
        println!(
            "2.25 M area samples: raw {raw_ms:.0} ms, packed cold {cold_ms:.0} ms, warm {warm_ms:.0} ms"
        );
    }

    #[test]
    fn a_small_texture_stays_as_it_is() {
        let tiny = sheet(64, 64).packed();
        assert!(matches!(tiny.rgba, Pixels::Raw(_)));
    }

    /// The area sample as it was written before perf-r68 (four bilinear taps, each preparing
    /// its own row and column and dividing every alpha): the prepared taps must equal it.
    fn area_reference(tex: &Texture, u: f32, v: f32) -> [u8; 4] {
        let linear = |u: f32, v: f32| {
            let fy = (1.0 - v) * tex.height as f32 - 0.5;
            let y0 = fy.floor();
            let ty = fy - y0;
            let (ya, yb) = (
                (y0 as u32).min(tex.height - 1),
                ((y0 + 1.0) as u32).min(tex.height - 1),
            );
            let fx = u * tex.width as f32 - 0.5;
            let x0 = fx.floor();
            let tx = fx - x0;
            let at = |dx: f32, y: u32| tex.texel((x0 + dx).max(0.0) as u32, y);
            let corners = [
                (at(0.0, ya), (1.0 - tx) * (1.0 - ty)),
                (at(1.0, ya), tx * (1.0 - ty)),
                (at(0.0, yb), (1.0 - tx) * ty),
                (at(1.0, yb), tx * ty),
            ];
            let mut acc = [0.0f32; 4];
            for (px, w) in corners {
                let a = f32::from(px[3]) / 255.0;
                acc[0] += f32::from(px[0]) * a * w;
                acc[1] += f32::from(px[1]) * a * w;
                acc[2] += f32::from(px[2]) * a * w;
                acc[3] += a * w;
            }
            if acc[3] <= 0.0 {
                return [0u8; 4];
            }
            let q = |c: f32| (c / acc[3]).round().clamp(0.0, 255.0) as u8;
            [
                q(acc[0]),
                q(acc[1]),
                q(acc[2]),
                (acc[3] * 255.0).round().clamp(0.0, 255.0) as u8,
            ]
        };
        let (dx, dy) = (0.5 / tex.width as f32, 0.5 / tex.height as f32);
        let mut acc = [0.0f32; 4];
        for (ou, ov) in [(-dx, -dy), (dx, -dy), (-dx, dy), (dx, dy)] {
            let px = linear(u + ou, v + ov);
            let a = f32::from(px[3]) / 255.0;
            acc[0] += f32::from(px[0]) * a;
            acc[1] += f32::from(px[1]) * a;
            acc[2] += f32::from(px[2]) * a;
            acc[3] += a;
        }
        if acc[3] <= 0.0 {
            return [0, 0, 0, 0];
        }
        let q = |c: f32| (c / acc[3]).round().clamp(0.0, 255.0) as u8;
        [
            q(acc[0]),
            q(acc[1]),
            q(acc[2]),
            (acc[3] * 255.0 / 4.0).round().clamp(0.0, 255.0) as u8,
        ]
    }

    #[test]
    fn the_prepared_area_taps_equal_the_per_pixel_area_sample() {
        // A 7x5 texture of pseudo-random texels with every kind of alpha (0, partial, 255).
        let mut seed = 0x2545_f491_u32;
        let mut next = || {
            seed ^= seed << 13;
            seed ^= seed >> 17;
            seed ^= seed << 5;
            seed
        };
        let rgba: Vec<u8> = (0..7 * 5 * 4)
            .map(|i| {
                let r = next() as u8;
                if i % 4 == 3 && r < 60 {
                    0
                } else if i % 4 == 3 && r > 200 {
                    255
                } else {
                    r
                }
            })
            .collect();
        let tex = Texture::from_rgba(7, 5, rgba).unwrap();
        // A magnified grid's u and v, the edges past both ends included.
        for row in 0..37 {
            let v = -0.05 + 1.1 * ((row as f32 + 0.5) / 37.0);
            let taps = tex.area_row(v);
            for col in 0..53 {
                let u = -0.05 + 1.1 * ((col as f32 + 0.5) / 53.0);
                let want = area_reference(&tex, u, v);
                assert_eq!(tex.sample_area(u, v), want, "u {u} v {v}");
                assert_eq!(tex.sample_area_taps(&tex.area_column(u), &taps), want);
            }
        }
    }

    #[test]
    fn the_probe_order_is_tga_dds_then_the_levels_from_the_top() {
        let c = texture_candidates("x");
        assert_eq!(c.first().map(String::as_str), Some("texture/x.tga"));
        assert_eq!(c.get(1).map(String::as_str), Some("texture/x.dds"));
        assert_eq!(c.get(2).map(String::as_str), Some("texture/x_l12.tga"));
        assert_eq!(c.last().map(String::as_str), Some("texture/x_l0.dds"));
    }

    #[test]
    fn flipping_reverses_whole_rows() {
        let px = [1u8, 2, 3, 4, 5, 6, 7, 8, 9, 10, 11, 12];
        // One pixel wide, three rows high: the rows reverse.
        assert_eq!(
            flip_rows(&px, 1, 3),
            vec![9, 10, 11, 12, 5, 6, 7, 8, 1, 2, 3, 4]
        );
        assert_eq!(flip_rows(&px, 3, 1), px.to_vec(), "one row is its own flip");
        assert_eq!(
            flip_rows(&px, 5, 5),
            px.to_vec(),
            "a size mismatch is left alone"
        );
    }

    /// An in-memory source: one shipped sheet, and the paths a mod holds.
    struct Sheets {
        files: Vec<(&'static str, Vec<u8>)>,
        modded: Vec<&'static str>,
    }

    impl AssetSource for Sheets {
        fn read(&self, path: &str) -> Option<Vec<u8>> {
            self.files
                .iter()
                .find(|(p, _)| *p == path)
                .map(|(_, bytes)| bytes.clone())
        }

        fn overridden(&self, path: &str) -> bool {
            self.modded.contains(&path)
        }
    }

    /// A bottom-up 32-bit TGA of one colour and alpha.
    fn tga(side: u16, bgra: [u8; 4]) -> Vec<u8> {
        let mut out = vec![0u8; 18];
        out[2] = 2;
        out[12..14].copy_from_slice(&side.to_le_bytes());
        out[14..16].copy_from_slice(&side.to_le_bytes());
        out[16] = 32;
        out[17] = 8;
        out.extend((0..usize::from(side) * usize::from(side)).flat_map(|_| bgra));
        out
    }

    /// A BC7 mode-6 block of one colour: both endpoints alike, every index 0.
    fn solid_block(alpha: u8) -> [u8; 16] {
        let p = u128::from(alpha & 1);
        let a = u128::from(alpha >> 1);
        let mut bits = 1u128 << 6;
        let mut at = 7;
        for value in [5, 5, 10, 10, 15, 15, a, a] {
            bits |= value << at;
            at += 7;
        }
        bits |= p << at | p << (at + 1);
        bits.to_le_bytes()
    }

    /// A KTX2 of `side` texels square with one alpha, with its whole chain.
    fn ktx2(side: u32, alpha: u8) -> Vec<u8> {
        use sf_image::ktx2::{full_level_count, level_side, AlphaClass, Ktx2Format, Ktx2Image};
        let levels = (0..full_level_count(side, side))
            .map(|i| {
                let bytes = Ktx2Format::Bc7Srgb
                    .level_bytes(level_side(side, i), level_side(side, i))
                    .unwrap();
                solid_block(alpha).repeat(bytes / 16)
            })
            .collect();
        let image = Ktx2Image {
            format: Ktx2Format::Bc7Srgb,
            width: side,
            height: side,
            levels,
            alpha: AlphaClass::Translucent,
            verdicts: None,
        };
        image.write(1).unwrap()
    }

    fn loader(modded: Vec<&'static str>, hd: Vec<u8>) -> AssetLoader {
        AssetLoader::new(Sheets {
            files: vec![
                ("texture/ui_panel.tga", tga(8, [1, 2, 3, 128])),
                ("texture/figure_x.tga", tga(8, [1, 2, 3, 128])),
            ],
            modded,
        })
        .with_hd_sheets(Box::new(move |_| Some(hd.clone())))
    }

    #[test]
    fn a_skin_quad_draws_the_hd_sheet_and_fixed_texel_readers_do_not() {
        let mut l = loader(Vec::new(), ktx2(16, 130));
        assert_eq!(l.skin_texture("ui_panel").unwrap().width(), 16);
        assert_eq!(
            l.texture("ui_panel").unwrap().width(),
            8,
            "the masks and fonts"
        );
        assert_eq!(
            l.skin_texture("figure_x").unwrap().width(),
            8,
            "not a ui sheet"
        );
    }

    #[test]
    fn an_hd_sheet_that_lost_the_see_through_alpha_is_refused() {
        // The shipped panel is half see-through; the HD copy drew it solid, or dropped it.
        for alpha in [255, 0] {
            let mut l = loader(Vec::new(), ktx2(16, alpha));
            assert_eq!(l.skin_texture("ui_panel").unwrap().width(), 8, "{alpha}");
        }
        // Neither the original's own size nor a fraction of it is an upscale.
        for side in [8, 12] {
            let mut l = loader(Vec::new(), ktx2(side, 128));
            assert_eq!(l.skin_texture("ui_panel").unwrap().width(), 8, "{side}");
        }
    }

    /// The limit is 20 texels in a thousand, wherever they lie: a sheet at it is an upscale, one
    /// texel more is not, whether the check meets them first or last.
    #[test]
    fn a_sheet_is_refused_at_the_first_texel_past_the_limit() {
        let sheet = |side: u32, texel: &dyn Fn(u32, u32) -> u8| {
            let mut rgba = Vec::new();
            for y in 0..side {
                for x in 0..side {
                    rgba.extend_from_slice(&[9, 9, 9, texel(x, y)]);
                }
            }
            Texture::from_rgba(side, side, rgba).unwrap()
        };
        // 50 x 50 texels: 50 wrong ones are allowed.
        let original = sheet(50, &|_, _| 200);
        for last in [false, true] {
            for (wrong, matches) in [(0, true), (50, true), (51, false), (2500, false)] {
                let hd = sheet(100, &|x, y| {
                    let at = y / 2 * 50 + x / 2;
                    let at = if last { 2499 - at } else { at };
                    if at < wrong {
                        0
                    } else {
                        200
                    }
                });
                assert_eq!(
                    hd_sheet_matches(&original, &hd),
                    matches,
                    "{wrong} wrong, last {last}"
                );
            }
        }
    }

    /// Two loaders over one cache decode a sheet once and hold one copy; the cache keeps
    /// nothing alive, so once no loader holds it the next one loads it again.
    #[test]
    fn a_shared_sheet_is_one_copy_and_the_cache_holds_none() {
        let cache = SheetCache::default();
        let mut first = loader(Vec::new(), ktx2(16, 130)).with_sheet_cache(cache.clone());
        let mut second = loader(Vec::new(), ktx2(16, 130)).with_sheet_cache(cache.clone());
        let a = first.skin_texture("ui_panel").unwrap();
        let b = second.skin_texture("ui_panel").unwrap();
        assert!(Arc::ptr_eq(&a, &b));
        assert!(second.skin_texture("ui_missing").is_none());
        let seen = Arc::downgrade(&a);
        drop((a, b, first, second));
        assert_eq!(seen.strong_count(), 0, "the cache keeps nothing alive");
        let mut third = loader(Vec::new(), ktx2(16, 130)).with_sheet_cache(cache);
        assert_eq!(third.skin_texture("ui_panel").unwrap().width(), 16);
    }

    #[test]
    fn a_mods_sheet_wins_over_the_base_games_hd_copy() {
        let mut l = loader(vec!["texture/ui_panel.tga"], ktx2(16, 128));
        assert_eq!(l.skin_texture("ui_panel").unwrap().width(), 8);
    }

    #[test]
    fn sampling_measures_v_from_the_bottom() {
        // 1x2 texture: top texel red, bottom texel blue.
        let t = Texture::from_rgba(1, 2, vec![255, 0, 0, 255, 0, 0, 255, 255]).unwrap();
        assert_eq!(t.sample(0.5, 0.99), [255, 0, 0, 255]);
        assert_eq!(t.sample(0.5, 0.01), [0, 0, 255, 255]);
        assert!(Texture::from_rgba(2, 2, vec![0; 3]).is_none());
    }

    #[test]
    fn a_loose_font_sheet_wins_over_the_corpus_and_other_files_stay_in_the_corpus() {
        let base = std::env::temp_dir().join(format!("openforce-looseover-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&base);
        for (tree, font, art) in [
            (
                "corpus",
                b"archived 14px".as_slice(),
                b"corpus art".as_slice(),
            ),
            ("install", b"loose 14px".as_slice(), b"loose art".as_slice()),
        ] {
            std::fs::create_dir_all(base.join(tree).join("texture")).unwrap();
            std::fs::write(
                base.join(tree)
                    .join("texture/font_fonttable_0512_14px_l9.tga"),
                font,
            )
            .unwrap();
            std::fs::write(base.join(tree).join("texture/ui_panel.tga"), art).unwrap();
        }
        let source = LooseOver::new(
            DirSource::new(base.join("corpus")),
            base.join("install"),
            "font_fonttable_",
        );
        assert_eq!(
            source
                .read("texture/font_fonttable_0512_14px_l9.tga")
                .as_deref(),
            Some(b"loose 14px".as_slice()),
            "the installation's loose font sheet wins"
        );
        assert_eq!(
            source.read("texture/ui_panel.tga").as_deref(),
            Some(b"corpus art".as_slice()),
            "every other file stays the corpus's"
        );
        // A sheet the install's loose folder lacks falls back to the corpus (e.g. an archived
        // sheet with no loose override).
        std::fs::write(
            base.join("corpus/texture/font_fonttable_0512_10px_l9.tga"),
            b"archived 10px",
        )
        .unwrap();
        assert_eq!(
            source
                .read("texture/font_fonttable_0512_10px_l9.tga")
                .as_deref(),
            Some(b"archived 10px".as_slice())
        );
        let _ = std::fs::remove_dir_all(&base);
    }
}
