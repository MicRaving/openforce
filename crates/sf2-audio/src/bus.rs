// SPDX-License-Identifier: GPL-3.0-or-later
//! The tables around the sound sets: the volume multipliers of `config.xml`, the music categories'
//! cross-fade durations and the animation jobs' cross-fade durations.
//!
//! Both cross-fade documents are called `crossfadedurationtable.xml` and both carry the root
//! `<crossFadeTable>`, but they are different tables and the executable reads them with different
//! readers:
//!
//! * `base/sound/crossfadedurationtable.xml` - the **music** table. `default="2000"` and one
//!   `<crossFade startTrack="kSoundCategory…" duration="…"/>` per sound category, durations in
//!   milliseconds (`[data]`; the nine category names are the executable's, `0x00B6F1B8` ..
//!   `0x00B6F278`). Two of its lines are not XML at all (`<targetTrack="kSoundCategoryBattle">`)
//!   and are reported, not dropped (SF2-AUDIO-XFADE).
//! * `base/data/crossfadedurationtable.xml` - the **animation job** table.
//!   `<crossFade startJob="kVisJobIdle" duration="0.1">kVisJobWalk …</crossFade>`: a start job,
//!   a duration in seconds and the jobs the figure may switch to
//!   (`src: 0x0073AE40 [decomp]`, which reads `crossFade`, `duration` and `startJob` and splits
//!   the text on spaces).
//!
//! `config.xml` is `./base/sound/config.xml` with the root `<soundVolume>`
//! (`src: 0x00535550 [decomp]`, literals `0x00C91D40` and `0x00C91D44`): one multiplier per sound
//! kind, and the file's own comment says what each one is for.

use crate::sets::{self, Error};

/// A sound category of the music manager (`0x00B6F1B8` .. `0x00B6F278`, in the executable's own
/// spelling, misspelling included).
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum SoundCategory {
    /// `kSoundCategoryNone`.
    None,
    /// `kSoundCategoryBattle`.
    Battle,
    /// `kSoundCategoryNight`.
    Night,
    /// `kSoundCategoryCutScene`.
    CutScene,
    /// `kSoundCategoryAtmposhere` (sic).
    Atmposhere,
    /// `kSoundCategoryOpening`.
    Opening,
    /// `kSoundCategoryUiMenu`.
    UiMenu,
    /// `kSoundCategoryLocation`.
    Location,
    /// `kSoundCategoryPlatform`.
    Platform,
    /// A name outside the manager's nine; kept so a mod is never reinterpreted.
    Unknown(String),
}

impl SoundCategory {
    /// Read a `startTrack` value.
    #[must_use]
    pub fn of(name: &str) -> Self {
        match name {
            "kSoundCategoryNone" => Self::None,
            "kSoundCategoryBattle" => Self::Battle,
            "kSoundCategoryNight" => Self::Night,
            "kSoundCategoryCutScene" => Self::CutScene,
            "kSoundCategoryAtmposhere" => Self::Atmposhere,
            "kSoundCategoryOpening" => Self::Opening,
            "kSoundCategoryUiMenu" => Self::UiMenu,
            "kSoundCategoryLocation" => Self::Location,
            "kSoundCategoryPlatform" => Self::Platform,
            other => Self::Unknown(other.to_string()),
        }
    }

    /// The name the data writes.
    #[must_use]
    pub fn name(&self) -> &str {
        match self {
            Self::None => "kSoundCategoryNone",
            Self::Battle => "kSoundCategoryBattle",
            Self::Night => "kSoundCategoryNight",
            Self::CutScene => "kSoundCategoryCutScene",
            Self::Atmposhere => "kSoundCategoryAtmposhere",
            Self::Opening => "kSoundCategoryOpening",
            Self::UiMenu => "kSoundCategoryUiMenu",
            Self::Location => "kSoundCategoryLocation",
            Self::Platform => "kSoundCategoryPlatform",
            Self::Unknown(name) => name,
        }
    }
}

/// The music manager's cross-fade table: a default and one duration per start category.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct CrossFadeDurations {
    /// The `default` attribute, in milliseconds.
    pub default_ms: Option<u32>,
    /// One duration per start category, in milliseconds; a later record for the same category
    /// replaces an earlier one.
    pub entries: std::collections::BTreeMap<SoundCategory, u32>,
    /// Markup and elements this reader did not use.
    pub unknown: Vec<String>,
}

impl CrossFadeDurations {
    /// The fade for a start category: its own record, else the table's default.
    #[must_use]
    pub fn fade_ms(&self, category: &SoundCategory) -> Option<u32> {
        self.entries.get(category).copied().or(self.default_ms)
    }
}

/// Read the music categories' cross-fade table (`base/sound/crossfadedurationtable.xml`).
pub fn read_cross_fade_durations(bytes: &[u8]) -> Result<CrossFadeDurations, Error> {
    let (tree, mut unknown) = crate::sets::read_tree(bytes)?;
    if tree.name != "crossFadeTable" {
        return Err(Error::NotASet {
            expected: "crossFadeTable",
            found: tree.name.clone(),
        });
    }
    let default_ms = tree.u32("default")?;
    let mut entries = std::collections::BTreeMap::new();
    // The shipped file nests two `crossFade` records inside another one (its `</crossFade>` is
    // misplaced), and the engine's reader sees them as flat records, so this one does too.
    collect_cross_fades(&tree, &mut entries, &mut unknown, 0)?;
    Ok(CrossFadeDurations {
        default_ms,
        entries,
        unknown,
    })
}

/// Read the `crossFade` records of a table, descending into a record that contains further ones.
fn collect_cross_fades(
    node: &crate::sets::Node,
    entries: &mut std::collections::BTreeMap<SoundCategory, u32>,
    unknown: &mut Vec<String>,
    depth: usize,
) -> Result<(), Error> {
    if depth > 4 {
        return Ok(());
    }
    for child in &node.children {
        if child.name != "crossFade" {
            if node.name == "crossFadeTable" {
                unknown.push(format!("<{}> inside <crossFadeTable>", child.name));
            } else {
                unknown.push(format!("<{}> inside <crossFade>", child.name));
            }
            continue;
        }
        let Some(start) = child.attr("startTrack") else {
            return Err(Error::Missing {
                element: "crossFade".to_string(),
                what: "a startTrack attribute",
            });
        };
        let Some(duration) = child.u32("duration")? else {
            return Err(Error::Missing {
                element: "crossFade".to_string(),
                what: "a duration attribute",
            });
        };
        entries.insert(SoundCategory::of(start), duration);
        collect_cross_fades(child, entries, unknown, depth + 1)?;
    }
    Ok(())
}

/// One animation job's cross-fade entry: where it starts from, how long it takes and the jobs it
/// may switch to.
#[derive(Debug, Clone, PartialEq)]
pub struct JobCrossFade {
    /// The `startJob` attribute (a `kVisJob…` name).
    pub start_job: String,
    /// The `duration` attribute, in seconds.
    pub duration: f32,
    /// The jobs named in the element's text, in file order.
    pub targets: Vec<String>,
}

/// The animation jobs' cross-fade table (`base/data/crossfadedurationtable.xml`).
#[derive(Debug, Clone, PartialEq, Default)]
pub struct JobCrossFades {
    /// The entries, in file order.
    pub entries: Vec<JobCrossFade>,
    /// Markup and elements this reader did not use.
    pub unknown: Vec<String>,
}

impl JobCrossFades {
    /// The fade from one job to another: the last entry that names both.
    #[must_use]
    pub fn duration(&self, from: &str, to: &str) -> Option<f32> {
        self.entries
            .iter()
            .rev()
            .find(|entry| entry.start_job == from && entry.targets.iter().any(|t| t == to))
            .map(|entry| entry.duration)
    }
}

/// Read the animation jobs' cross-fade table (`base/data/crossfadedurationtable.xml`).
pub fn read_job_cross_fades(bytes: &[u8]) -> Result<JobCrossFades, Error> {
    let (tree, mut unknown) = crate::sets::read_tree(bytes)?;
    if tree.name != "crossFadeTable" {
        return Err(Error::NotASet {
            expected: "crossFadeTable",
            found: tree.name.clone(),
        });
    }
    let mut entries = Vec::new();
    for child in &tree.children {
        if child.name != "crossFade" {
            unknown.push(format!("<{}> inside <crossFadeTable>", child.name));
            continue;
        }
        let Some(start_job) = child.attr("startJob") else {
            return Err(Error::Missing {
                element: "crossFade".to_string(),
                what: "a startJob attribute",
            });
        };
        let Some(duration) = child.f32("duration")? else {
            return Err(Error::Missing {
                element: "crossFade".to_string(),
                what: "a duration attribute",
            });
        };
        let targets = child.text.split_whitespace().map(str::to_string).collect();
        entries.push(JobCrossFade {
            start_job: start_job.to_string(),
            duration,
            targets,
        });
    }
    Ok(JobCrossFades { entries, unknown })
}

/// What one volume multiplier of `config.xml` scales; the file's own comment names each one
/// (`[data]`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum VolumeKind {
    /// `anim`: unit animation sounds (steps, wing beats, attack and hit cries, idle).
    Anim,
    /// `atmo`: the atmosphere zones.
    Atmosphere,
    /// `fxfx`: the effect system (spells and effects in general).
    Effect,
    /// `scri`: sounds a script plays.
    Script,
    /// `uiui`: UI sounds (clicks, quest book, signals).
    Ui,
    /// `weap`: weapon impacts in combat.
    Weapon,
    /// `staf`: wand effects - the comment says "not implemented" and the shipped file has no key.
    Staff,
    /// `spee`: speech - the comment says it was replaced by the speech slider and the shipped file
    /// has no key.
    Speech,
}

impl VolumeKind {
    /// The attribute name the file writes.
    #[must_use]
    pub fn key(&self) -> &'static str {
        match self {
            Self::Anim => "anim",
            Self::Atmosphere => "atmo",
            Self::Effect => "fxfx",
            Self::Script => "scri",
            Self::Ui => "uiui",
            Self::Weapon => "weap",
            Self::Staff => "staf",
            Self::Speech => "spee",
        }
    }

    /// Every kind, in the file's own order.
    pub const ALL: [VolumeKind; 8] = [
        VolumeKind::Anim,
        VolumeKind::Atmosphere,
        VolumeKind::Effect,
        VolumeKind::Script,
        VolumeKind::Ui,
        VolumeKind::Weapon,
        VolumeKind::Staff,
        VolumeKind::Speech,
    ];
}

/// `./base/sound/config.xml`: the six volume multipliers the shipped file writes, plus any extra
/// key a mod adds.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct SoundVolumeConfig {
    /// The multipliers; `None` when the document does not write that key (the original then keeps
    /// the value its sound object was built with, so this crate does not invent one).
    pub multipliers: std::collections::BTreeMap<VolumeKind, f32>,
    /// Keys outside [`VolumeKind`], as `(name, value)`; a value that is not a number is reported in
    /// `unknown` instead.
    pub extra: Vec<(String, f32)>,
    /// Markup and attributes this reader did not use.
    pub unknown: Vec<String>,
}

impl SoundVolumeConfig {
    /// The multiplier for one kind.
    #[must_use]
    pub fn multiplier(&self, kind: VolumeKind) -> Option<f32> {
        self.multipliers.get(&kind).copied()
    }
}

/// Read `./base/sound/config.xml`.
pub fn read_sound_volume(bytes: &[u8]) -> Result<SoundVolumeConfig, Error> {
    let (tree, mut unknown) = crate::sets::read_tree(bytes)?;
    if tree.name != "soundVolume" {
        return Err(Error::NotASet {
            expected: "soundVolume",
            found: tree.name.clone(),
        });
    }
    let mut multipliers = std::collections::BTreeMap::new();
    let mut extra = Vec::new();
    for (name, raw) in &tree.attrs {
        let known = VolumeKind::ALL
            .iter()
            .find(|kind| kind.key().eq_ignore_ascii_case(name));
        let Some(value) = sets::parse_f32(raw) else {
            unknown.push(format!("{name}=\"{raw}\" is not a number"));
            continue;
        };
        match known {
            Some(kind) => {
                multipliers.insert(*kind, value);
            }
            None => extra.push((name.clone(), value)),
        }
    }
    for child in &tree.children {
        unknown.push(format!("<{}> inside <soundVolume>", child.name));
    }
    Ok(SoundVolumeConfig {
        multipliers,
        extra,
        unknown,
    })
}

/// Whether a tree carries an attribute, for the tests of the shared reader.
#[cfg(test)]
fn has(node: &crate::sets::Node, name: &str) -> bool {
    node.attr(name).is_some()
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

    #[test]
    fn the_music_cross_fade_table_tolerates_the_broken_lines() {
        let text = r#"<crossFadeTable default="2000">
            <crossFade startTrack="kSoundCategoryNone" duration="1000">
                <targetTrack="kSoundCategoryBattle">
                <targetTrack="kSoundCategoryNight">
            </crossFade>
            <crossFade startTrack="kSoundCategoryBattle" duration="1000"/>
            <crossFade startTrack="kSoundCategoryNight" duration="5000"/>
            <crossFade startTrack="kSoundCategoryAtmposhere" duration="2500"/>
        </crossFadeTable>"#;
        let table = read_cross_fade_durations(text.as_bytes()).expect("read");
        assert_eq!(table.default_ms, Some(2000));
        assert_eq!(table.fade_ms(&SoundCategory::Night), Some(5000));
        assert_eq!(table.fade_ms(&SoundCategory::Atmposhere), Some(2500));
        // A category without a record falls back to the table's default.
        assert_eq!(table.fade_ms(&SoundCategory::Location), Some(2000));
        // The two pseudo-tags are reported, not dropped.
        assert_eq!(
            table
                .unknown
                .iter()
                .filter(|note| note.contains("targetTrack="))
                .count(),
            2,
            "{:?}",
            table.unknown
        );
        assert_eq!(
            SoundCategory::of("kSoundCategoryAtmposhere"),
            SoundCategory::Atmposhere
        );
        assert_eq!(
            SoundCategory::of("kSoundCategoryX"),
            SoundCategory::Unknown("kSoundCategoryX".to_string())
        );
    }

    #[test]
    fn the_job_cross_fade_table_reads_start_duration_and_targets() {
        let text = r#"<crossFadeTable>
            <crossFade startJob="kVisJobIdle" duration="2.0">kVisJobWalk kVisJobRun</crossFade>
            <crossFade startJob="kVisJobWalk" duration="0.1">kVisJobIdle</crossFade>
        </crossFadeTable>"#;
        let table = read_job_cross_fades(text.as_bytes()).expect("read");
        assert_eq!(table.entries.len(), 2);
        assert_eq!(table.duration("kVisJobIdle", "kVisJobWalk"), Some(2.0));
        assert_eq!(table.duration("kVisJobIdle", "kVisJobRun"), Some(2.0));
        assert_eq!(table.duration("kVisJobWalk", "kVisJobIdle"), Some(0.1));
        assert_eq!(table.duration("kVisJobIdle", "kVisJobDie"), None);
    }

    #[test]
    fn the_wrong_cross_fade_document_is_refused() {
        // A job table through the category reader: no startTrack.
        assert!(matches!(
            read_cross_fade_durations(
                b"<crossFadeTable><crossFade startJob=\"a\" duration=\"1\"/></crossFadeTable>"
            ),
            Err(Error::Missing { .. })
        ));
        // A category table through the job reader: no startJob.
        assert!(matches!(
            read_job_cross_fades(b"<crossFadeTable><crossFade startTrack=\"kSoundCategoryNone\" duration=\"1\"/></crossFadeTable>"),
            Err(Error::Missing { .. })
        ));
        assert!(matches!(
            read_cross_fade_durations(b"<fxSoundSet/>"),
            Err(Error::NotASet { .. })
        ));
    }

    #[test]
    fn the_volume_multipliers_keep_the_six_keys_and_the_extra_ones() {
        let text = r#"<soundVolume anim="0.7" atmo="0.8" fxfx="0.8" scri="0.8" uiui="0.6" weap="0.8" modx="0.25"/>"#;
        let config = read_sound_volume(text.as_bytes()).expect("read");
        assert_eq!(config.multiplier(VolumeKind::Anim), Some(0.7));
        assert_eq!(config.multiplier(VolumeKind::Atmosphere), Some(0.8));
        assert_eq!(config.multiplier(VolumeKind::Ui), Some(0.6));
        // The file does not write these two (the comment explains why).
        assert_eq!(config.multiplier(VolumeKind::Staff), None);
        assert_eq!(config.multiplier(VolumeKind::Speech), None);
        assert_eq!(config.extra, vec![("modx".to_string(), 0.25)]);
        assert!(config.unknown.is_empty());
        assert_eq!(VolumeKind::ALL.len(), 8);
    }

    #[test]
    fn a_missing_multiplier_is_none_not_a_guess() {
        let config = read_sound_volume(br#"<soundVolume anim="0.7"/>"#).expect("read");
        assert_eq!(config.multiplier(VolumeKind::Anim), Some(0.7));
        assert_eq!(config.multiplier(VolumeKind::Weapon), None);
    }

    #[test]
    fn a_bad_number_is_reported() {
        let config = read_sound_volume(br#"<soundVolume anim="loud" weap="0.8"/>"#).expect("read");
        assert_eq!(config.multiplier(VolumeKind::Anim), None);
        assert_eq!(config.multiplier(VolumeKind::Weapon), Some(0.8));
        assert_eq!(config.unknown.len(), 1);
    }

    #[test]
    fn the_tree_helper_sees_attributes() {
        // `Node::attr` is case-insensitive, which is how the one `stereovolume` spelling reads.
        let node = crate::sets::Node {
            name: "atmoSet".to_string(),
            attrs: vec![("stereovolume".to_string(), "0.69".to_string())],
            ..crate::sets::Node::default()
        };
        assert!(has(&node, "stereoVolume"));
    }
}
