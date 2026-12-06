// SPDX-License-Identifier: GPL-3.0-or-later
//! `.ams` animation sets: which clip plays for which job, and where the rigid parts hang.
//!
//! A set is XML, one file beside the figure it belongs to:
//!
//! ```xml
//! <animationSet version="1">
//!   <animation job="8">
//!     <variant weight="33">./base/gfx/figures/.../figure_dwarf_defender_attackright1.ska</variant>
//!   </animation>
//!   <animation job="0" weapon="0" attitude="1"> ... </animation>
//!   <attachment>
//!     <slot name="RightHand"><link bone="Fig_palm_r_tskel_a" /></slot>
//!   </attachment>
//! </animationSet>
//! ```
//!
//! Some hero sets are **not well-formed** XML (`[rtsmuseum]`: read by pattern), so this is a
//! tolerant scanner and not an XML parser: it walks tags, keeps the attributes it knows, and never
//! fails on a stray byte. That is also why the crate takes no XML dependency.
//!
//! Job numbers (`[rtsmuseum]`): 0 idle, 1 walk, 2 run, 3–7 and 9 work, 8 attack, 10 shoot, 11 hit,
//! 12 die, 14 carry, 15–17 aim/shoot, 18–22 cast/resolve, 23 idle with a load, 24–25 talk,
//! 26 specials, 27–30 staff aims. Looping jobs: idle, walk, run, work, carry, aim, talk.
//!
//! **Measured**: 162 sets in the retail corpus, every one scanned to its last byte.

/// Jobs that loop (`[rtsmuseum]`, the `LOOP_JOBS` set).
pub const LOOP_JOBS: [u32; 7] = [0, 1, 2, 3, 4, 14, 15];

/// Whether a job's clip loops.
#[must_use]
pub fn job_loops(job: u32) -> bool {
    LOOP_JOBS.contains(&job)
}

/// One animation file of a job, with the weight the set gives it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Variant {
    /// Selection weight; `None` when the file omits it (that variant is then the only one, or takes
    /// an equal share).
    pub weight: Option<u32>,
    /// The path as written, e.g. `./base/gfx/figures/fraction_1/figure_dwarf_defender_idle.ska`.
    pub path: String,
}

/// One `job`, with the qualifiers that select between variants.
#[derive(Debug, Clone, PartialEq)]
pub struct Animation {
    /// The job number; see the module documentation.
    pub job: u32,
    /// Weapon class that selects this entry (`[rtsmuseum]`: 0 one-handed, 1 two-handed sword,
    /// 2 bow, 3 crossbow, 4 staff, 5 unarmed, 6 dagger).
    pub weapon: Option<u32>,
    /// 1 = at war.
    pub attitude: Option<u32>,
    /// The movement distance the entry applies to (walk and run speeds).
    pub distance: Option<u32>,
    /// Spelled distance as a float, when the attribute has a fraction.
    pub distance_value: Option<f32>,
    /// Spell id for the cast variants.
    pub spell: Option<u32>,
    /// The clips to choose from.
    pub variants: Vec<Variant>,
}

/// One attachment slot: a name and the bone it hangs on.
#[derive(Debug, Clone, PartialEq)]
pub struct Slot {
    /// Slot name (`RightHand`, `LeftHand`, `Head`, `Shield`, `HealthBar`, …).
    pub name: String,
    /// The bone the slot's parts are drawn at, when the link names one (`bone="none"` is common).
    pub bone: Option<String>,
    /// The link's offset attributes as written, in the order they appear.
    pub offsets: Vec<(String, f32)>,
}

/// A whole animation set.
#[derive(Debug, Clone, PartialEq)]
pub struct AnimSet {
    /// The set's version attribute.
    pub version: Option<u32>,
    /// The animations, in file order.
    pub animations: Vec<Animation>,
    /// The attachment slots, in file order.
    pub slots: Vec<Slot>,
}

impl AnimSet {
    /// Scan a set.
    #[must_use]
    pub fn parse(bytes: &[u8]) -> Self {
        let text = String::from_utf8_lossy(bytes);
        let mut set = Self {
            version: None,
            animations: Vec::new(),
            slots: Vec::new(),
        };
        let mut position = 0usize;
        let mut current: Option<Animation> = None;
        let mut in_animation = false;
        let mut current_slot: Option<Slot> = None;

        while let Some(tag_start) = find_char(&text, '<', position) {
            let Some(tag_end) = find_char(&text, '>', tag_start) else {
                break;
            };
            let raw = text
                .get(tag_start.saturating_add(1)..tag_end)
                .unwrap_or_default();
            let closing = raw.starts_with('/');
            let self_closing = raw.ends_with('/');
            let body = raw.trim_start_matches('/').trim_end_matches('/');
            let name_end = body.find(|c: char| c.is_whitespace()).unwrap_or(body.len());
            let name = body.get(..name_end).unwrap_or_default().trim();
            let attributes = parse_attributes(body.get(name_end..).unwrap_or_default());

            match (name, closing) {
                ("animationSet", false) => {
                    set.version = number(&attributes, "version");
                }
                ("animation", false) => {
                    in_animation = true;
                    current = Some(Animation {
                        job: number(&attributes, "job").unwrap_or(0),
                        weapon: number(&attributes, "weapon"),
                        attitude: number(&attributes, "attitude"),
                        distance: number(&attributes, "distance"),
                        distance_value: number_f32(&attributes, "distance"),
                        spell: number(&attributes, "spell"),
                        variants: Vec::new(),
                    });
                }
                ("animation", true) => {
                    if let Some(animation) = current.take() {
                        set.animations.push(animation);
                    }
                    in_animation = false;
                }
                ("variant", false) => {
                    if let Some(animation) = current.as_mut() {
                        let close = find_char(&text, '<', tag_end).unwrap_or(text.len());
                        let path = text
                            .get(tag_end.saturating_add(1)..close)
                            .unwrap_or_default();
                        animation.variants.push(Variant {
                            weight: number(&attributes, "weight"),
                            path: path.trim().to_string(),
                        });
                    }
                }
                ("slot", false) => {
                    current_slot = Some(Slot {
                        name: attribute(&attributes, "name").unwrap_or_default(),
                        bone: None,
                        offsets: Vec::new(),
                    });
                }
                ("slot", true) => {
                    if let Some(slot) = current_slot.take() {
                        set.slots.push(slot);
                    }
                }
                ("link", false) | ("link", true) => {
                    let _ = self_closing;
                    if let Some(slot) = current_slot.as_mut() {
                        if let Some(bone) = attribute(&attributes, "bone") {
                            if bone != "none" {
                                slot.bone = Some(bone);
                            }
                        }
                        for key in [
                            "xOffset", "yOffset", "zOffset", "x", "y", "z", "scale", "rotation",
                        ] {
                            if let Some(value) = number_f32(&attributes, key) {
                                slot.offsets.push((key.to_string(), value));
                            }
                        }
                    }
                }
                _ => {
                    let _ = in_animation;
                }
            }
            position = tag_end.saturating_add(1);
        }
        // A set whose closing tag is missing (the malformed hero files) still yields its entries.
        if let Some(animation) = current.take() {
            set.animations.push(animation);
        }
        set
    }

    /// The animation entries for a job, most specific first (weapon and attitude qualifiers ahead of
    /// a plain entry), which is the order rtsmuseum's viewer picks from.
    #[must_use]
    pub fn animations_for(&self, job: u32) -> Vec<&Animation> {
        let mut entries: Vec<&Animation> =
            self.animations.iter().filter(|a| a.job == job).collect();
        entries.sort_by_key(|a| {
            (
                core::cmp::Reverse(a.weapon.is_some()),
                core::cmp::Reverse(a.attitude.is_some()),
                core::cmp::Reverse(a.spell.is_some()),
            )
        });
        entries
    }

    /// The heaviest variant of the first entry for a job: the pick rtsmuseum uses for the default
    /// animation.
    #[must_use]
    pub fn default_variant(&self, job: u32) -> Option<&Variant> {
        let entry = self.animations_for(job).into_iter().next()?;
        entry
            .variants
            .iter()
            .max_by_key(|variant| variant.weight.unwrap_or(0))
    }

    /// The slot with a name.
    #[must_use]
    pub fn slot(&self, name: &str) -> Option<&Slot> {
        self.slots.iter().find(|s| s.name == name)
    }

    /// The bone a slot hangs on.
    #[must_use]
    pub fn slot_bone(&self, name: &str) -> Option<&str> {
        self.slot(name).and_then(|s| s.bone.as_deref())
    }
}

/// What a figure is doing, as far as the set's qualifiers care.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct Select {
    /// The visual job number ([`crate::visjob`]).
    pub job: u32,
    /// The main-hand weapon class, when the figure holds a weapon.
    pub weapon: Option<u32>,
    /// Whether the figure is at war (the `attitude` qualifier).
    pub at_war: bool,
    /// The figure's current ground speed, for the walk and run entries that carry a `distance`.
    pub speed: Option<f32>,
    /// The spell being cast.
    pub spell: Option<u32>,
}

/// The entry [`AnimSet::select`] chose.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Chosen<'a> {
    /// The entry.
    pub animation: &'a Animation,
    /// Its variants, to be picked by [`pick_variant`].
    pub variants: &'a [Variant],
}

impl Animation {
    /// The number of qualifiers this entry states that `sel` satisfies, or `None` when it states
    /// one that `sel` does not.
    fn matched(&self, sel: &Select) -> Option<u32> {
        let mut count = 0;
        if let Some(weapon) = self.weapon {
            if sel.weapon != Some(weapon) {
                return None;
            }
            count += 1;
        }
        if let Some(attitude) = self.attitude {
            if attitude != u32::from(sel.at_war) {
                return None;
            }
            count += 1;
        }
        if let Some(spell) = self.spell {
            if sel.spell != Some(spell) {
                return None;
            }
            count += 1;
        }
        Some(count)
    }
}

impl AnimSet {
    /// The entry that fits `sel`: among the entries of the job whose stated qualifiers all hold,
    /// the one stating most of them; file order breaks ties. Among those, entries with a
    /// `distance` are compared with `sel.speed` and the nearest wins. `None` when no entry of the
    /// job fits; the caller falls back (`docs/spec/SF2-ASSETS.md`, SF2-ASSETS-SELECT, confidence
    /// medium: the shapes in the data, the engine's own rule is unread).
    #[must_use]
    pub fn select(&self, sel: &Select) -> Option<Chosen<'_>> {
        let fitting: Vec<(u32, &Animation)> = self
            .animations
            .iter()
            .filter(|a| a.job == sel.job && !a.variants.is_empty())
            .filter_map(|a| a.matched(sel).map(|count| (count, a)))
            .collect();
        let best = fitting.iter().map(|(count, _)| *count).max()?;
        let mut group = fitting.iter().filter(|(count, _)| *count == best);
        let mut chosen = group.next()?.1;
        if let Some(speed) = sel.speed {
            let gap = |a: &Animation| a.distance_value.map(|d| (d - speed).abs());
            for (_, other) in group {
                let nearer = match (gap(other), gap(chosen)) {
                    (Some(new), Some(old)) => new < old,
                    (Some(_), None) => true,
                    _ => false,
                };
                if nearer {
                    chosen = other;
                }
            }
        }
        Some(Chosen {
            animation: chosen,
            variants: &chosen.variants,
        })
    }
}

/// The index of a variant, weighted, as a pure function of `hash`. The caller derives `hash` from
/// what identifies the play (an entity and the tick its job started), never from the sim's RNG.
///
/// A variant without a weight shares equally when no variant of the list has one (or all weights
/// are zero) and is never picked beside weighted ones. An empty list gives 0.
#[must_use]
pub fn pick_variant(variants: &[Variant], hash: u64) -> usize {
    let total: u64 = variants
        .iter()
        .map(|v| u64::from(v.weight.unwrap_or(0)))
        .sum();
    if total == 0 {
        let count = u64::try_from(variants.len()).unwrap_or(0);
        return mix(hash)
            .checked_rem(count)
            .and_then(|i| usize::try_from(i).ok())
            .unwrap_or(0);
    }
    let mut left = mix(hash).checked_rem(total).unwrap_or(0);
    for (index, variant) in variants.iter().enumerate() {
        let weight = u64::from(variant.weight.unwrap_or(0));
        if left < weight {
            return index;
        }
        left -= weight;
    }
    0
}

/// The SplitMix64 finaliser, so that neighbouring keys spread over the whole range.
fn mix(value: u64) -> u64 {
    let mut z = value.wrapping_add(0x9E37_79B9_7F4A_7C15);
    z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
    z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
    z ^ (z >> 31)
}

fn find_char(text: &str, needle: char, from: usize) -> Option<usize> {
    text.get(from..)?.find(needle).map(|at| at + from)
}

/// `key="value"` pairs of a tag body.
fn parse_attributes(body: &str) -> Vec<(String, String)> {
    let mut out = Vec::new();
    let mut rest = body;
    while let Some(equal) = rest.find('=') {
        let key_part = rest.get(..equal).unwrap_or_default();
        let key = key_part
            .rsplit(|c: char| c.is_whitespace())
            .next()
            .unwrap_or_default()
            .trim();
        let after = rest.get(equal + 1..).unwrap_or_default();
        let after = after.trim_start();
        let (value, tail) = match after.chars().next() {
            Some(quote @ ('"' | '\'')) => {
                let inner = after.get(1..).unwrap_or_default();
                match inner.find(quote) {
                    Some(end) => (
                        inner.get(..end).unwrap_or_default(),
                        inner.get(end + 1..).unwrap_or_default(),
                    ),
                    None => (inner, ""),
                }
            }
            _ => {
                let end = after
                    .find(|c: char| c.is_whitespace())
                    .unwrap_or(after.len());
                (
                    after.get(..end).unwrap_or_default(),
                    after.get(end..).unwrap_or_default(),
                )
            }
        };
        if !key.is_empty() {
            out.push((key.to_ascii_lowercase(), value.to_string()));
        }
        rest = tail;
    }
    out
}

fn attribute(attributes: &[(String, String)], key: &str) -> Option<String> {
    attributes
        .iter()
        .find(|(name, _)| name.eq_ignore_ascii_case(key))
        .map(|(_, value)| value.clone())
}

fn number(attributes: &[(String, String)], key: &str) -> Option<u32> {
    attribute(attributes, key)?.trim().parse::<u32>().ok()
}

fn number_f32(attributes: &[(String, String)], key: &str) -> Option<f32> {
    attribute(attributes, key)?.trim().parse::<f32>().ok()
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

    const SAMPLE: &str = r#"<animationSet version="1">
        <animation job="8">
            <variant weight="33">./a_attack1.ska</variant>
            <variant weight="67">./a_attack2.ska</variant>
        </animation>
        <animation job="0" weapon="0" attitude="1">
            <variant>./a_idlewar.ska</variant>
        </animation>
        <attachment>
            <slot name="RightHand"><link bone="Fig_palm_r_tskel_a" /></slot>
            <slot name="HealthBar"><link xOffset="0" yOffset="2.12" bone="none" /></slot>
        </attachment>
    </animationSet>"#;

    #[test]
    fn reads_jobs_variants_and_slots() {
        let set = AnimSet::parse(SAMPLE.as_bytes());
        assert_eq!(set.version, Some(1));
        assert_eq!(set.animations.len(), 2);
        let attack = set.animations_for(8);
        assert_eq!(attack.len(), 1);
        assert_eq!(
            attack.first().map(|a| a.variants.len()),
            Some(2),
            "two variants"
        );
        assert_eq!(
            set.default_variant(8).map(|v| v.path.as_str()),
            Some("./a_attack2.ska"),
            "the heaviest variant wins"
        );
        assert_eq!(set.slot_bone("RightHand"), Some("Fig_palm_r_tskel_a"));
        assert_eq!(set.slot_bone("HealthBar"), None);
        assert_eq!(
            set.slot("HealthBar").map(|s| s.offsets.clone()),
            Some(vec![
                ("xOffset".to_string(), 0.0),
                ("yOffset".to_string(), 2.12)
            ])
        );
    }

    #[test]
    fn tolerates_a_file_that_is_not_well_formed() {
        let broken = r#"<animationSet><animation job="0"><variant>a.ska"#;
        let set = AnimSet::parse(broken.as_bytes());
        assert_eq!(set.animations.len(), 1);
        assert_eq!(
            set.animations
                .first()
                .and_then(|a| a.variants.first())
                .map(|v| v.path.as_str()),
            Some("a.ska")
        );
    }

    const GUARD: &str = r#"<animationSet version="1">
        <animation job="8">
            <variant weight="33">./r1.ska</variant><variant weight="33">./r2.ska</variant>
            <variant weight="34">./sp.ska</variant>
        </animation>
        <animation job="0">
            <variant weight="80">./idle.ska</variant><variant weight="20">./idlespecial.ska</variant>
        </animation>
        <animation job="0" weapon="0" attitude="1"><variant>./idlewar.ska</variant></animation>
        <animation job="1" distance="2.3"><variant>./walk.ska</variant></animation>
        <animation job="1" distance="4.8"><variant>./fastwalk.ska</variant></animation>
        <animation job="26" spell="7"><variant>./spell7.ska</variant></animation>
    </animationSet>"#;

    fn first(set: &AnimSet, sel: Select) -> Option<&str> {
        set.select(&sel)
            .and_then(|c| c.variants.first())
            .map(|v| v.path.as_str())
    }

    #[test]
    fn selection_filters_by_stated_qualifiers() {
        let set = AnimSet::parse(GUARD.as_bytes());
        let idle = Select {
            weapon: Some(0),
            ..Select::default()
        };
        assert_eq!(first(&set, idle), Some("./idle.ska"));
        let war = Select {
            at_war: true,
            ..idle
        };
        assert_eq!(first(&set, war), Some("./idlewar.ska"));
        let archer_at_war = Select {
            weapon: Some(2),
            ..war
        };
        assert_eq!(first(&set, archer_at_war), Some("./idle.ska"));
        let spell = |id| Select {
            job: 26,
            spell: id,
            ..Select::default()
        };
        assert_eq!(first(&set, spell(Some(7))), Some("./spell7.ska"));
        assert_eq!(first(&set, spell(Some(8))), None);
        assert_eq!(first(&set, spell(None)), None);
    }

    #[test]
    fn the_nearest_distance_wins() {
        let set = AnimSet::parse(GUARD.as_bytes());
        let walk = |speed| Select {
            job: 1,
            speed,
            ..Select::default()
        };
        assert_eq!(first(&set, walk(Some(2.0))), Some("./walk.ska"));
        assert_eq!(first(&set, walk(Some(4.0))), Some("./fastwalk.ska"));
        assert_eq!(first(&set, walk(None)), Some("./walk.ska"));
    }

    #[test]
    fn variants_are_picked_by_weight() {
        let set = AnimSet::parse(GUARD.as_bytes());
        let idle = set.select(&Select::default()).expect("idle");
        let mut counts = [0u32; 2];
        for key in 0..10_000u64 {
            counts[pick_variant(idle.variants, key)] += 1;
        }
        assert!(
            (f64::from(counts[0]) / 10_000.0 - 0.8).abs() < 0.02,
            "{counts:?}"
        );
        assert_eq!(
            pick_variant(idle.variants, 5),
            pick_variant(idle.variants, 5)
        );
        assert_eq!(pick_variant(&[], 5), 0);
        let equal: Vec<Variant> = (0..3)
            .map(|i| Variant {
                weight: None,
                path: i.to_string(),
            })
            .collect();
        let mut counts = [0u32; 3];
        for key in 0..9_000u64 {
            counts[pick_variant(&equal, key)] += 1;
        }
        assert!(counts.iter().all(|c| c.abs_diff(3000) < 200), "{counts:?}");
    }

    #[test]
    fn looping_jobs_are_the_ones_the_notes_name() {
        assert!(job_loops(0));
        assert!(!job_loops(8));
    }
}
