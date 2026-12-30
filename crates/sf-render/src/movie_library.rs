// SPDX-License-Identifier: GPL-3.0-or-later
//! The movies every figure library registers, read from the script that registers them
//! (`object/object_figure_init.lua`), and the engine's choice among them (FIG-JOB-T4).
//!
//! The script is run as it ships, against host objects that only write down what it registers:
//! `CDrwMovieLibrary:AddNewMovie(job, subtype, variant)`, `AddAnimation(file)` and
//! `SetRangeAndModes(from, to, mode)`. Nothing of its rows is copied into the code, so a mod that
//! changes a row or adds a library is read the same way.
//!
//! A library is keyed by its name in the script's `Movies` table, which is what an item's
//! `animset` names - not by the file prefix (`base_name`), which may differ (the gargoyle, the
//! cattle, the dervish that borrows the elf's files). `Movies` is a local of the script, so the
//! names are learnt through the script's own last step: it registers every row of `sql_item`, and
//! here `sql_item` holds one probe row per library.
//!
//! The lookups are the engine's: 0x008AED60 counts a movie's variants from 0 to the first hole (a
//! file that does not ship leaves one), 0x008AEDD0 falls back from the subtype to the job's
//! default and then to the library's (the idle), and 0x007DBE10 tries a blow's rows in its order.

use std::cell::RefCell;
use std::collections::{BTreeMap, BTreeSet};
use std::rc::Rc;
use std::sync::Arc;

use sf_game::handlers::SpecialBlow;
use sf_lua::{State, Table, Tag, UserData, Value, R};

use crate::effects::library::{lua_string, native, run_script, table_of};
use crate::figure_anim::{ClipKind, Grip, BOW, CROSSBOW};
use crate::movie_consts::MOVIE_CONSTANTS;

/// The movie jobs of 0x007DB5F0 (the `kGdJob*` ids the libraries key their rows with).
pub mod job {
    /// `kGdJobGroupNothing`: the idles, by modifier.
    pub const NOTHING: u16 = 1;
    /// `kGdJobCast`.
    pub const CAST: u16 = 43;
    /// `kGdJobHitTargetRange1`: the draw of a shot.
    pub const AIM: u16 = 71;
    /// `kGdJobHitTargetRange2`: its release.
    pub const SHOOT: u16 = 74;
    /// `kGdJobMeleeAbility`.
    pub const MELEE_ABILITY: u16 = 81;
    /// `kGdJobCriticalHit`.
    pub const CRITICAL_HIT: u16 = 111;
    /// `kGdJobCastResolve`.
    pub const CAST_RESOLVE: u16 = 138;
    /// `kGdJobStoop`: jobs 10, 30 and 114 are drawn with it (0x006E3AD0).
    pub const STOOP: u16 = 147;
    /// `kGdJobStrike`, `kGdJobStab`, `kGdJobPunch`: what job 40 is drawn as.
    pub const STRIKE: u16 = 149;
    pub const STAB: u16 = 150;
    pub const PUNCH: u16 = 151;
}

/// The value of a constant the figure script may name (`kGdJobStrike`, `kDrwAnimLeft`).
pub fn constant(name: &str) -> Option<u16> {
    MOVIE_CONSTANTS
        .iter()
        .find(|(known, _)| *known == name)
        .map(|(_, value)| *value as u16)
}

/// The modifiers (`kDrwAnim*`) the pick hands to a lookup as the subtype. The pick has one more,
/// `kDrwAnimDeathBlow` (107, job flag 0x2000), which no living figure can show: 0x006FA035 sets the
/// flag on the dying Assassin itself after its death job began, and every blow starts by clearing
/// it (0x006E2180), so the dark elf's `deathblow` movie is never drawn (FIG-JOB-T4).
mod modifier {
    pub const FRONT: u16 = 10;
    pub const SHOULDER: u16 = 11;
    pub const MAGIC: u16 = 12;
    pub const FISH: u16 = 13;
    pub const LEFT: u16 = 100;
    pub const SHIELD: u16 = 101;
    pub const BOTH: u16 = 102;
    pub const STAFF: u16 = 103;
    pub const SCYTHE_HIT: u16 = 105;
    pub const ROUND_HIT: u16 = 106;
}

/// One row of a library: the job and its subtype.
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct MovieKey {
    pub job: u16,
    pub sub: u16,
}

/// `149/101`, as the row table of FIG-JOB-T4 and a scenario's `clip == Movie(149/101)` write it.
impl std::fmt::Debug for MovieKey {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{}/{}", self.job, self.sub)
    }
}

impl MovieKey {
    pub const fn new(job: u16, sub: u16) -> MovieKey {
        MovieKey { job, sub }
    }

    /// Whether this is the library's standing movie, which [`ClipKind::Idle`] already is.
    fn is_idle(self) -> bool {
        self.sub == 0 && matches!(self.job, 0 | job::NOTHING)
    }
}

/// How a movie runs over its job (`SetRangeAndModes`' last argument).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum PlayMode {
    /// At its own speed from the job's start, holding the last frame: what a row without a mode
    /// gets ("default for playmode is Clamped", the script).
    #[default]
    Clamped,
    /// `kDrwPlayLooped`.
    Looped,
    /// `kDrwPlayStretched`: once over the job's own time, however long the clip is.
    Stretched,
}

impl PlayMode {
    fn of(mode: f64) -> PlayMode {
        if mode == 1.0 {
            PlayMode::Looped
        } else if mode == 4.0 {
            PlayMode::Stretched
        } else {
            PlayMode::Clamped
        }
    }
}

/// A registered movie: its variants' file stems (`figure_animal_wolf_attackspecial1`), in the
/// engine's order, and its play mode.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct MovieRow {
    pub files: Vec<String>,
    pub play: PlayMode,
}

/// One blow, as 0x007DB5F0 reads it for job 40.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Blow {
    /// The weapon type of the right hand's block.
    pub right: u16,
    /// The other block's weapon type when this blow is the left hand's (flag 0x4000000 clear).
    pub left: Option<u16>,
    /// Whether the left-hand slot holds a shield (item sub-category 9).
    pub shield: bool,
    /// The bit a one-handed or two-handed sword reads to stab instead of strike ([`stabs`]).
    pub stab: bool,
    /// The mark 0x006E0830 set for this blow.
    pub special: Option<SpecialBlow>,
}

impl Blow {
    /// The movie job, the subtype and the modifier (0 for none) of the blow.
    pub fn pick(&self) -> (u16, u16, u16) {
        let mut movie = job::STRIKE;
        let mut with = 0;
        match self.right {
            2 | 19 => movie = job::PUNCH,
            3 => movie = job::STAB,
            4..=7 | 18 => {
                if self.right == 4 && self.stab {
                    movie = job::STAB;
                }
                if self.shield {
                    with = modifier::SHIELD;
                }
            }
            8 | 13..=15 => with = modifier::STAFF,
            9..=12 => {
                if self.right == 9 && self.stab {
                    movie = job::STAB;
                }
                with = modifier::BOTH;
            }
            _ => {}
        }
        let mut sub = self.right;
        if let Some(left) = self.left {
            with = modifier::LEFT;
            sub = left;
        }
        match self.special {
            Some(SpecialBlow::Scythe) => sub = modifier::SCYTHE_HIT,
            Some(SpecialBlow::Whirlwind) => sub = modifier::ROUND_HIT,
            None => {}
        }
        (movie, sub, with)
    }
}

/// The number 0x007DB5F0 draws a figure's choice from: its id and the step the movie begins at.
fn draw(slot: u16, step: u32, factor: u32) -> u32 {
    u32::from(slot)
        .wrapping_add(step)
        .wrapping_mul(factor)
        .wrapping_add(0x00BC_614E)
}

/// Whether a sword stabs this time (weapon types 4 and 9).
pub fn stabs(slot: u16, step: u32) -> bool {
    draw(slot, step, 0x4E6D) & 0x1_0000 != 0
}

/// Which of the two shooting styles a figure without a crossbow draws with; job 71 keeps the
/// answer for its release (draw object +0x131).
pub fn second_style(slot: u16, step: u32) -> bool {
    (draw(slot, step, 0x41C6_4E6D) >> 16) & 1 != 0
}

/// The shooting style of one shot: chosen with the draw (job 71) and kept for its release (job 74).
/// The draw object keeps it in one byte (+0x131), which every draw writes before the release reads
/// it; a figure whose draw was not drawn (out of the camera's reach) must not release in the style
/// of an earlier shot, so ours keeps with the style the tick its draw ends.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ShotStyle {
    /// The second of the two styles.
    pub second: bool,
    /// The tick the draw ends and the release begins.
    release: i64,
}

impl ShotStyle {
    /// The style of the draw that runs from tick `began` to tick `ends`.
    pub fn of_draw(slot: u16, began: i64, ends: i64) -> ShotStyle {
        ShotStyle {
            second: second_style(slot, began as u32),
            release: ends,
        }
    }

    /// The style of the release that begins at tick `began`: that of the draw before it when
    /// `kept` is that draw's. Else the draw was not seen (a loaded save, a figure that came into
    /// reach) and the style is chosen now (ours).
    pub fn of_release(kept: Option<ShotStyle>, slot: u16, began: i64) -> ShotStyle {
        kept.filter(|k| k.release == began)
            .unwrap_or_else(|| ShotStyle::of_draw(slot, began, began))
    }
}

/// The variant of a blow's or a shot's movie: one step of the engine's own variant stream
/// (0x008AEDD0) from a seed of the figure and the tick its blow began, so a replay and a second
/// look at the same fight show the same blows. The library's shared stream, which the engine
/// uses, depends on what else was drawn (ours, brief strikes214 item 2).
pub fn blow_variant(slot: u16, step: u32, count: usize) -> usize {
    let n = (draw(slot, step, 0xC1C6_4E6D) >> 16) & 0x7FFF;
    n as usize % count.max(1)
}

/// The modifier a carried good gives (0x007D9EC0); `None` for empty hands.
pub fn load_modifier(good: u8) -> Option<u16> {
    match good {
        0 => None,
        3 => Some(modifier::SHOULDER),
        11 => Some(modifier::FISH),
        18 | 19 => Some(modifier::MAGIC),
        _ => Some(modifier::FRONT),
    }
}

/// One figure library.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct MovieLibrary {
    rows: BTreeMap<MovieKey, MovieRow>,
}

impl MovieLibrary {
    /// The rows, by job and subtype.
    pub fn rows(&self) -> impl Iterator<Item = (MovieKey, &MovieRow)> {
        self.rows.iter().map(|(k, r)| (*k, r))
    }

    /// The row registered under exactly this key.
    pub fn row(&self, key: MovieKey) -> Option<&MovieRow> {
        self.rows.get(&key)
    }

    fn strict(&self, job: u16, sub: u16) -> Option<MovieKey> {
        let key = MovieKey::new(job, sub);
        self.rows.contains_key(&key).then_some(key)
    }

    /// The row the engine plays for `job` and `sub` (0x008AEDD0): the subtype's, else the job's
    /// default, else the library's.
    pub fn find(&self, job: u16, sub: u16) -> Option<MovieKey> {
        self.strict(job, sub)
            .or_else(|| self.strict(job, 0))
            .or_else(|| self.strict(0, 0))
    }

    /// The row a blow plays (0x007DBE10, job 40): the weapon's (or the special blow's), the
    /// modifier's, the movie job's default, the weapon's strike, then the modifier's strike with
    /// the usual fallbacks.
    pub fn blow(&self, blow: &Blow) -> Option<MovieKey> {
        let (movie, sub, with) = blow.pick();
        self.strict(movie, sub)
            .or_else(|| self.strict(movie, with))
            .or_else(|| self.strict(movie, 0))
            .or_else(|| self.strict(job::STRIKE, sub))
            .or_else(|| self.find(job::STRIKE, with))
    }

    /// Every row a figure that holds `grip` can come to play as [`ClipKind::Movie`]: what a model
    /// loads.
    pub fn reachable(&self, grip: Grip) -> BTreeSet<MovieKey> {
        let mut out = BTreeSet::new();
        let specials = [
            None,
            Some(SpecialBlow::Scythe),
            Some(SpecialBlow::Whirlwind),
        ];
        for left in [None, grip.left_weapon()] {
            for stab in [false, true] {
                for special in specials {
                    out.extend(self.blow(&Blow {
                        right: grip.weapon,
                        left,
                        shield: grip.shield,
                        stab,
                        special,
                    }));
                }
            }
        }
        for second in [false, true] {
            for shot in [job::AIM, job::SHOOT] {
                out.extend(self.find(shot, grip.shot_style(second)));
            }
        }
        out.extend(self.find(job::MELEE_ABILITY, 0));
        for load in [
            0,
            modifier::FRONT,
            modifier::SHOULDER,
            modifier::MAGIC,
            modifier::FISH,
        ] {
            out.extend(self.find(job::STOOP, load));
            out.extend(self.find(job::NOTHING, load));
        }
        out.retain(|key| !key.is_idle());
        out
    }

    /// The row one of the clip kinds that name a whole job plays.
    pub fn row_of(&self, kind: ClipKind) -> Option<&MovieRow> {
        let key = match kind {
            ClipKind::Movie(key) => key,
            ClipKind::Cast => self.find(job::CAST, 0)?,
            ClipKind::Resolve => self.find(job::CAST_RESOLVE, 0)?,
            ClipKind::ResolveSelf => self.find(job::CAST_RESOLVE, 1)?,
            ClipKind::Hit => self.find(job::CRITICAL_HIT, 0)?,
            _ => return None,
        };
        (!key.is_idle()).then(|| self.row(key))?
    }
}

/// A resolved row as the clip kind a model plays it as.
pub fn kind_of(key: Option<MovieKey>) -> ClipKind {
    match key {
        Some(key) if !key.is_idle() => ClipKind::Movie(key),
        _ => ClipKind::Idle,
    }
}

impl Grip {
    /// The left hand's weapon type, when the second block is a hand weapon's.
    pub fn left_weapon(self) -> Option<u16> {
        (!matches!(self.ranged, 0 | BOW | CROSSBOW)).then_some(self.ranged)
    }

    /// The subtype of a shot (0x007DB5F0, job 71): the crossbow's own, else one of two styles.
    pub fn shot_style(self, second: bool) -> u16 {
        if self.ranged == CROSSBOW {
            CROSSBOW
        } else {
            4 + u16::from(second)
        }
    }
}

/// Every library of the script that some figure uses.
#[derive(Clone, Debug, Default)]
pub struct MovieLibraries {
    by_name: BTreeMap<String, Arc<MovieLibrary>>,
    /// What went wrong while the script ran (nothing with the shipped one).
    pub notes: Vec<String>,
}

/// The mesh name of the probe rows; the script asks nothing of it but that it begins `figure_`.
const PROBE: &str = "figure_openforce_library_";

/// The first item id of the probe rows, past every item the script registers by hand.
const PROBE_ITEM: usize = 1_000_000;

impl MovieLibraries {
    /// Run the script and keep the libraries called `names`. `read` gives a file of the install by
    /// its path, `ships` whether `animation/<stem>.bob` is there.
    pub fn load(
        read: &dyn Fn(&str) -> Option<Vec<u8>>,
        ships: impl Fn(&str) -> bool + 'static,
        names: &BTreeSet<String>,
    ) -> MovieLibraries {
        let names: Vec<&String> = names.iter().collect();
        let host = Rc::new(RefCell::new(Host::default()));
        let mut st = State::new();
        sf_lua::install(&mut st);
        let ran = install_host(&host, &mut st, ships, &names)
            .and_then(|()| run_script(&mut st, read, "object_figure_init"));
        let mut out = MovieLibraries::default();
        if let Err(e) = ran {
            // The libraries registered before the failure are not known by name: the script
            // names them last. Without one a figure keeps the generic clip names.
            out.notes.push(format!("object_figure_init: {}", e.message));
        }
        let host = host.borrow();
        for (probe, library) in &host.named {
            if let (Some(name), Some(rows)) = (names.get(*probe), host.libraries.get(*library)) {
                out.by_name
                    .insert((*name).clone(), Arc::new(library_of(rows)));
            }
        }
        out
    }

    /// The library an item's `animset` names.
    pub fn get(&self, name: &str) -> Option<Arc<MovieLibrary>> {
        self.by_name.get(name).cloned()
    }

    /// The libraries and their names.
    pub fn iter(&self) -> impl Iterator<Item = (&str, &MovieLibrary)> {
        self.by_name.iter().map(|(n, l)| (n.as_str(), l.as_ref()))
    }
}

/// The registered variants up to the first hole (0x008AED60).
fn library_of(rows: &Registered) -> MovieLibrary {
    let mut library = MovieLibrary::default();
    for (key, variants) in rows {
        let mut row = MovieRow::default();
        for (n, (variant, (file, play))) in variants.iter().enumerate() {
            if usize::from(*variant) != n {
                break;
            }
            if n == 0 {
                row.play = *play;
            }
            row.files.push(file.clone());
        }
        if !row.files.is_empty() {
            library.rows.insert(*key, row);
        }
    }
    library
}

// ---- the host -----------------------------------------------------------------------------

/// A library as the script fills it: `(job, subtype)` to `variant` to the file and its mode.
type Registered = BTreeMap<MovieKey, BTreeMap<u16, (String, PlayMode)>>;

#[derive(Default)]
struct Host {
    libraries: Vec<Registered>,
    /// Which library the probe row `n` was registered with.
    named: BTreeMap<usize, usize>,
}

const HANDLE_TAG: Tag = 43;

/// What a host object stands for.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Handle {
    Library(usize),
    Movie(usize, MovieKey, u16),
    /// Anything the rows do not depend on: the object library, a figure object, a sound.
    Other,
}

fn handle(h: Handle) -> Value {
    Value::UserData(UserData::new(HANDLE_TAG, h))
}

fn handle_of(v: Option<&Value>) -> Option<Handle> {
    match v {
        Some(Value::UserData(u)) => u.downcast_ref::<Handle>().copied(),
        _ => None,
    }
}

fn word(args: &[Value], i: usize) -> Option<u16> {
    let n = args.get(i).and_then(Value::as_number)?;
    (0.0..=f64::from(u16::MAX)).contains(&n).then_some(n as u16)
}

/// A method call on a host object; `args` without the object itself.
fn method(host: &RefCell<Host>, on: Handle, name: &str, args: &[Value]) -> Vec<Value> {
    let mut host = host.borrow_mut();
    match (on, name) {
        (Handle::Library(library), "AddNewMovie") => {
            // The script always gives a job; a missing subtype or variant is 0.
            let Some(job) = word(args, 0) else {
                return vec![handle(Handle::Other)];
            };
            let key = MovieKey::new(job, word(args, 1).unwrap_or(0));
            return vec![handle(Handle::Movie(
                library,
                key,
                word(args, 2).unwrap_or(0),
            ))];
        }
        (Handle::Movie(library, key, variant), "AddAnimation") => {
            if let (Some(rows), Some(file)) = (
                host.libraries.get_mut(library),
                args.first().and_then(lua_string),
            ) {
                let stem = file.strip_suffix(".boa").unwrap_or(&file).to_string();
                rows.entry(key)
                    .or_default()
                    .insert(variant, (stem, PlayMode::default()));
            }
            // The effect of the movie answers for it: only `SetRangeAndModes` matters.
            return vec![handle(on)];
        }
        (Handle::Movie(library, key, variant), "SetRangeAndModes") => {
            let row = host
                .libraries
                .get_mut(library)
                .and_then(|rows| rows.get_mut(&key))
                .and_then(|variants| variants.get_mut(&variant));
            if let (Some((_, play)), Some(mode)) = (row, args.get(2).and_then(Value::as_number)) {
                *play = PlayMode::of(mode);
            }
            return Vec::new();
        }
        _ => {}
    }
    // A figure object made with a library: the probe rows tell its name.
    let library = args.iter().find_map(|a| match handle_of(Some(a)) {
        Some(Handle::Library(n)) => Some(n),
        _ => None,
    });
    let probe = args.iter().find_map(|a| {
        let mesh = lua_string(a)?;
        let n = mesh.strip_prefix(PROBE)?.strip_suffix(".msh")?;
        n.parse::<usize>().ok()
    });
    if let (Some(library), Some(probe)) = (library, probe) {
        host.named.insert(probe, library);
    }
    vec![handle(Handle::Other)]
}

fn install_host(
    host: &Rc<RefCell<Host>>,
    st: &mut State,
    ships: impl Fn(&str) -> bool + 'static,
    names: &[&String],
) -> R<()> {
    for (name, value) in MOVIE_CONSTANTS {
        st.set_global(name, Value::num(*value));
    }
    let methods = Rc::clone(host);
    let index = native("gettable", move |_, args| {
        let (Some(on), Some(name)) = (handle_of(args.first()), args.get(1).and_then(lua_string))
        else {
            return Ok(vec![Value::Nil]);
        };
        let host = Rc::clone(&methods);
        let label = name.clone();
        Ok(vec![native(&name, move |_, args| {
            Ok(method(&host, on, &label, args.get(1..).unwrap_or(&[])))
        })])
    });
    st.tag_methods(HANDLE_TAG)
        .borrow_mut()
        .raw_set(Value::str("gettable"), index)?;

    let libraries = Rc::clone(host);
    st.set_global(
        "CDrwMovieLibrary",
        table_of(vec![(
            "new",
            native("CDrwMovieLibrary:new", move |_, _| {
                let mut host = libraries.borrow_mut();
                host.libraries.push(Registered::new());
                Ok(vec![handle(Handle::Library(host.libraries.len() - 1))])
            }),
        )])?,
    );
    st.set_global("ObjectLibrary", handle(Handle::Other));
    // No cue is looked up here: the rows' sounds are the sound side's.
    st.set_global("DrwSoundId", Value::Table(Table::shared()));
    st.set_global(
        "globals",
        native("globals", |st, _| Ok(vec![Value::Table(st.globals())])),
    );
    st.set_global("print", native("print", |_, _| Ok(Vec::new())));
    st.set_global(
        "FindAnim",
        native("FindAnim", move |_, args| {
            let found = args
                .first()
                .and_then(lua_string)
                .is_some_and(|name| ships(&name));
            Ok(vec![if found { Value::num(1.0) } else { Value::Nil }])
        }),
    );
    st.set_global(
        "FindMesh",
        native("FindMesh", |_, _| Ok(vec![Value::num(1.0)])),
    );
    st.set_global(
        "FindBones",
        native("FindBones", |_, _| Ok(vec![Value::Nil])),
    );
    // The figure rows of the item table, one per library; every other table is empty.
    let names: Vec<String> = names.iter().map(|n| (*n).clone()).collect();
    st.set_global(
        "doscript",
        native("doscript", move |_, args| {
            let rows = Table::shared();
            if args.first().and_then(lua_string).as_deref() == Some("sql_item") {
                for (n, name) in names.iter().enumerate() {
                    let row = table_of(vec![
                        ("meshmalecold", Value::str(&format!("{PROBE}{n}"))),
                        ("meshfemalecold", Value::str("<undefined>")),
                        ("animset", Value::str(name)),
                        ("cat", Value::num(0.0)),
                        ("subcat", Value::num(0.0)),
                    ])?;
                    rows.borrow_mut()
                        .raw_set(Value::num((PROBE_ITEM + n) as f64), row)?;
                }
            }
            Ok(vec![Value::Table(rows)])
        }),
    );
    Ok(())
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

    fn library(rows: &[(u16, u16)]) -> MovieLibrary {
        let mut out = MovieLibrary::default();
        for (job, sub) in rows {
            out.rows.insert(
                MovieKey::new(*job, *sub),
                MovieRow {
                    files: vec![format!("{job}_{sub}")],
                    play: PlayMode::Stretched,
                },
            );
        }
        out
    }

    fn blow(right: u16) -> Blow {
        Blow {
            right,
            ..Blow::default()
        }
    }

    #[test]
    fn a_blow_picks_its_job_and_modifier_by_the_right_weapon() {
        assert_eq!(blow(19).pick(), (job::PUNCH, 19, 0));
        assert_eq!(blow(3).pick(), (job::STAB, 3, 0));
        assert_eq!(blow(14).pick(), (job::STRIKE, 14, modifier::STAFF));
        assert_eq!(blow(10).pick(), (job::STRIKE, 10, modifier::BOTH));
        // A mouth (20) is no case of the switch: a strike.
        assert_eq!(blow(20).pick(), (job::STRIKE, 20, 0));
        let sword = Blow {
            shield: true,
            stab: true,
            ..blow(4)
        };
        assert_eq!(sword.pick(), (job::STAB, 4, modifier::SHIELD));
    }

    #[test]
    fn the_left_hand_and_the_special_blows_replace_the_subtype() {
        let left = Blow {
            left: Some(5),
            ..blow(4)
        };
        assert_eq!(left.pick(), (job::STRIKE, 5, modifier::LEFT));
        let whirl = Blow {
            special: Some(SpecialBlow::Whirlwind),
            ..blow(10)
        };
        assert_eq!(whirl.pick(), (job::STRIKE, 106, modifier::BOTH));
        let scythe = Blow {
            special: Some(SpecialBlow::Scythe),
            ..blow(14)
        };
        assert_eq!(scythe.pick(), (job::STRIKE, 105, modifier::STAFF));
    }

    #[test]
    fn a_blow_is_looked_up_in_the_engines_order() {
        let key = |j, s| Some(MovieKey::new(j, s));
        let lib = library(&[(0, 0), (149, 0), (149, 10), (149, 101), (150, 0)]);
        assert_eq!(lib.blow(&blow(10)), key(149, 10), "the weapon's own row");
        let shield = Blow {
            shield: true,
            ..blow(5)
        };
        assert_eq!(lib.blow(&shield), key(149, 101), "the modifier's");
        // A fist without a punch row strikes; without a strike row either it stands.
        assert_eq!(lib.blow(&blow(2)), key(149, 0));
        assert_eq!(library(&[(0, 0)]).blow(&blow(2)), key(0, 0));
        assert_eq!(kind_of(key(0, 0)), ClipKind::Idle);
    }

    #[test]
    fn a_shot_keeps_to_the_crossbow_or_one_of_two_styles() {
        let grip = |ranged| Grip {
            weapon: 4,
            ranged,
            shield: false,
        };
        assert_eq!(grip(17).shot_style(true), 17);
        assert_eq!(
            (grip(16).shot_style(false), grip(16).shot_style(true)),
            (4, 5)
        );
        assert_eq!(grip(16).left_weapon(), None);
        assert_eq!(grip(5).left_weapon(), Some(5));
    }

    /// A release follows its own draw, and never the draw of an earlier shot.
    #[test]
    fn a_release_keeps_the_style_of_its_own_draw() {
        // A draw whose style is not the one its release would choose for itself.
        let (began, ends) = (0..200)
            .map(|t| (t * 20, t * 20 + 13))
            .find(|(b, e)| second_style(7, *b as u32) != second_style(7, *e as u32))
            .unwrap();
        let draw = ShotStyle::of_draw(7, began, ends);
        let release = ShotStyle::of_release(Some(draw), 7, ends);
        assert_eq!(release, draw, "the draw's style, not one of its own");
        // Asked again on every frame of the release: the same.
        assert_eq!(ShotStyle::of_release(Some(release), 7, ends), draw);
        // The next shot's draw was not seen: its release does not take the old style.
        for later in (1..60).map(|n| ends + n * 20) {
            let own = ShotStyle::of_release(Some(draw), 7, later);
            assert_eq!(own.second, second_style(7, later as u32));
            assert_eq!(own, ShotStyle::of_release(None, 7, later));
            assert_eq!(ShotStyle::of_release(Some(own), 7, later), own);
        }
    }

    #[test]
    fn a_blows_variant_is_the_same_every_time_it_is_asked() {
        let of = |step| blow_variant(7, step, 3);
        let first: Vec<usize> = (0..60).map(|n| of(n * 12)).collect();
        assert_eq!(first, (0..60).map(|n| of(n * 12)).collect::<Vec<_>>());
        for v in 0..3 {
            assert!(first.contains(&v), "variant {v} comes up");
        }
        assert_eq!(blow_variant(7, 1, 0), 0);
    }

    /// The script's own shape in small: a missing file leaves a hole that ends the variants, a
    /// strike takes its `attack` name when that ships, and the library's name is the table's key.
    #[test]
    fn a_script_is_read_into_rows() {
        let script = br#"
            local Movies = {}
            function CreateMovieLib(t)
                local lib = CDrwMovieLibrary:new()
                for key, params in t do
                    if key ~= "base_name" then
                        for i = 1, getn(params) do
                            local name = t.base_name.."_"..params[i]
                            if key == "kGdJobStrike" and FindAnim(t.base_name.."_attack"..params[i]) then
                                name = t.base_name.."_attack"..params[i]
                            end
                            if FindAnim(name) then
                                local movie = lib:AddNewMovie(globals()[key], 0, i-1)
                                local effect = movie:AddAnimation(name..".boa")
                                if params.mode then effect:SetRangeAndModes(0, 1, params.mode) end
                            end
                        end
                    end
                end
                return lib
            end
            Movies.beast = CreateMovieLib{ base_name = "figure_wolf",
                kGdJobStrike = {"special1", "special2"; mode = kDrwPlayStretched},
                kGdJobCriticalHit = {"hit1", "gone", "hit3"},
            }
            for i, v in doscript("sql_item") do
                if Movies[v.animset] then
                    ObjectLibrary:CreateNewFigure(v.meshmalecold..".msh", Movies[v.animset], 0)
                end
            end
        "#;
        let ships = |name: &str| {
            [
                "figure_wolf_attackspecial1",
                "figure_wolf_attackspecial2",
                "figure_wolf_hit1",
                "figure_wolf_hit3",
            ]
            .contains(&name)
        };
        let names = BTreeSet::from(["beast".to_string(), "nobody".to_string()]);
        let read = |path: &str| {
            (path == "object/object_figure_init.lua").then(|| script.as_slice().to_vec())
        };
        let made = MovieLibraries::load(&read, ships, &names);
        assert!(made.notes.is_empty(), "{:?}", made.notes);
        assert!(made.get("nobody").is_none());
        let beast = made.get("beast").unwrap();
        let strike = beast.row(MovieKey::new(job::STRIKE, 0)).unwrap();
        assert_eq!(
            strike.files,
            ["figure_wolf_attackspecial1", "figure_wolf_attackspecial2"]
        );
        assert_eq!(strike.play, PlayMode::Stretched);
        let hit = beast.row(MovieKey::new(job::CRITICAL_HIT, 0)).unwrap();
        assert_eq!(
            hit.files,
            ["figure_wolf_hit1"],
            "the hole ends the variants"
        );
        assert_eq!(hit.play, PlayMode::Clamped);
    }
}
