// SPDX-License-Identifier: GPL-3.0-or-later
//! The lines every head is cut along (`tools/headmesh/lines.json`, read by eye off the shipped
//! paint) and its few options, in the head's own millimetres: across, and up.

use std::collections::BTreeMap;
use std::sync::OnceLock;

use serde_json::Value;

/// One list for the prototype and for this port.
const LINES: &str = include_str!("../../../../tools/headmesh/lines.json");

const MAX_POINTS: usize = 64;
/// No head is larger or stands higher than this (millimetres).
const MAX_MM: f64 = 20_000.0;

pub type Points = Vec<[f64; 2]>;

/// A painted eye: its upper and its lower lid line.
#[derive(Clone, Debug)]
pub struct Eye {
    /// Which of the driver's two eyes it is.
    pub left: bool,
    pub up: Points,
    pub low: Points,
}

/// How one head is made.
#[derive(Clone, Debug)]
pub struct Spec {
    pub lips: Points,
    /// The lip line without the fangs, where `lips` runs between them.
    pub calm: Option<Points>,
    pub zigzag: bool,
    pub eyes: Vec<Eye>,
    /// Edge length at the lip line, and how far above and below it the cut may lie.
    pub fine: f64,
    pub tall: f64,
    /// How far from the fitted face the skin still follows it.
    pub reach: f64,
    pub beard: bool,
    /// The jaw's axis (ahead, up) and its turn in degrees.
    pub hinge: [f64; 3],
    pub corner: Option<f64>,
    /// Between which heights the painted fangs stand.
    pub teeth_from: Option<[f64; 2]>,
    /// The fitted lips' two ends and height, where they cannot be found.
    pub fitted: Option<[f64; 3]>,
    /// The submesh whose sheet hangs before the mouth.
    pub over: Option<u32>,
    pub hair: bool,
    pub lid_more: f64,
    pub lid_under: bool,
    pub blink: bool,
    pub lip_colour: f64,
    pub lip_tone: f64,
    pub deep: [f64; 3],
    pub pocket: [f64; 3],
    pub back: f64,
    pub teeth: bool,
    pub teeth_wide: f64,
    pub teeth_fall: f64,
    pub bite: f64,
    /// A second sheet behind the mouth: how far back it reaches, how high, and from where on.
    pub hollow: Option<[f64; 3]>,
}

fn number(v: &Value) -> Option<f64> {
    v.as_f64().filter(|x| x.is_finite() && x.abs() < MAX_MM)
}

fn numbers<const N: usize>(v: &Value) -> Option<[f64; N]> {
    let list: Option<Vec<f64>> = v.as_array()?.iter().map(number).collect();
    list?.try_into().ok()
}

fn points(v: &Value) -> Option<Points> {
    let list: Option<Points> = v.as_array()?.iter().map(numbers).collect();
    let mut list = list?;
    list.sort_by(|a, b| a[0].total_cmp(&b[0]));
    let apart = list.windows(2).all(|w| w[1][0] - w[0][0] > 1e-3);
    (apart && (3..=MAX_POINTS).contains(&list.len())).then_some(list)
}

/// An entry that may be missing; `None` when it is there and damaged.
fn maybe<T>(v: &Value, key: &str, read: impl Fn(&Value) -> Option<T>) -> Option<Option<T>> {
    match v.get(key) {
        None => Some(None),
        Some(x) => read(x).map(Some),
    }
}

impl Spec {
    pub(super) fn read(v: &Value) -> Option<Spec> {
        let get = |k: &str, or: f64| maybe(v, k, number).map(|x| x.unwrap_or(or));
        let flag = |k: &str, or: bool| maybe(v, k, Value::as_bool).map(|x| x.unwrap_or(or));
        let three = |k: &str, or: [f64; 3]| maybe(v, k, numbers).map(|x| x.unwrap_or(or));
        let eyes: Option<Vec<Eye>> = v
            .get("eyes")?
            .as_array()?
            .iter()
            .map(|e| {
                Some(Eye {
                    left: e.get("left")?.as_bool()?,
                    up: points(e.get("up")?)?,
                    low: points(e.get("low")?)?,
                })
            })
            .collect();
        let hollow = |h: &Value| match numbers::<2>(h) {
            Some([back, high]) => Some([back, high, 3.0]),
            None => numbers(h),
        };
        Some(Spec {
            lips: points(v.get("lips")?)?,
            calm: maybe(v, "calm", points)?,
            zigzag: flag("zigzag", false)?,
            eyes: eyes.filter(|e| e.len() == 2)?,
            fine: get("fine", 2.0)?.max(0.5),
            tall: get("tall", 8.0)?,
            reach: get("reach", 60.0)?.max(1.0),
            beard: flag("beard", false)?,
            hinge: numbers(v.get("hinge")?)?,
            corner: maybe(v, "corner", number)?,
            teeth_from: maybe(v, "teeth_from", numbers)?,
            fitted: maybe(v, "fitted", numbers)?,
            over: maybe(v, "over", Value::as_u64)?.and_then(|x| u32::try_from(x).ok()),
            hair: flag("hair", false)?,
            lid_more: get("lidmore", 0.0)?,
            lid_under: flag("lidunder", false)?,
            blink: flag("blink", true)?,
            lip_colour: get("lipcolour", 3.0)?,
            lip_tone: get("liptone", 0.75)?,
            deep: three("deep", [70.0, 26.0, 22.0])?,
            pocket: three("pocket", [48.0, 13.0, 17.0])?,
            back: get("back", 1.5)?,
            teeth: flag("teeth", true)?,
            teeth_wide: get("teeth_wide", 0.92)?,
            teeth_fall: get("teeth_fall", 5.0)?,
            bite: get("bite", 1.0)?,
            hollow: maybe(v, "hollow", hollow)?,
        })
    }
}

fn all() -> &'static BTreeMap<String, Spec> {
    static ALL: OnceLock<BTreeMap<String, Spec>> = OnceLock::new();
    ALL.get_or_init(|| {
        let root: Value = serde_json::from_str(LINES).unwrap_or_default();
        let heads = root.as_object().into_iter().flatten();
        heads
            .filter_map(|(stem, v)| Some((stem.clone(), Spec::read(v)?)))
            .collect()
    })
}

/// How the head of `stem` is made; `None`: it is not among those that were.
pub fn spec(stem: &str) -> Option<&'static Spec> {
    all().get(&stem.to_ascii_lowercase())
}

/// Bump it whenever a change in this module's folder alters what a cut head looks like: every cut
/// head is then made again.
pub const CUT_VERSION: u32 = 3;

/// What the head of `stem` is made by: its lines and options as they are read, and
/// [`CUT_VERSION`]. 0: it has none.
pub fn lines_hash(stem: &str) -> u64 {
    spec(stem).map_or(0, |s| {
        sf_face::track::fnv1a64(format!("cut {CUT_VERSION} {s:?}").as_bytes()).max(1)
    })
}

/// The stems that have lines.
pub fn stems() -> impl Iterator<Item = &'static str> {
    all().keys().map(String::as_str)
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::indexing_slicing)]
mod tests {
    use super::*;

    /// Every option this port knows: one it does not would be left out silently.
    const KNOWN: [&str; 28] = [
        "lips",
        "calm",
        "zigzag",
        "eyes",
        "fine",
        "tall",
        "reach",
        "beard",
        "hinge",
        "corner",
        "teeth_from",
        "fitted",
        "over",
        "hair",
        "lidmore",
        "lidunder",
        "blink",
        "lipcolour",
        "liptone",
        "deep",
        "pocket",
        "back",
        "teeth",
        "teeth_wide",
        "teeth_fall",
        "bite",
        "hollow",
        "spread",
    ];

    #[test]
    fn every_head_of_the_list_reads() {
        let root: Value = serde_json::from_str(LINES).unwrap();
        let heads = root.as_object().unwrap();
        assert!(heads.len() > 100);
        for (n, v) in heads {
            assert!(spec(n).is_some(), "{n}");
            for key in v.as_object().unwrap().keys() {
                assert!(KNOWN.contains(&key.as_str()), "{n}: {key}");
            }
        }
        assert!(spec("figure_animal_wolf").is_none());
    }

    #[test]
    fn a_damaged_entry_is_no_head() {
        let good: Value = serde_json::from_str(LINES).unwrap();
        let good = &good["figure_hero_male_head_bald"];
        assert!(Spec::read(good).is_some());
        for (key, value) in [
            ("lips", serde_json::json!([[0, 1], [0, 2], [1, 3]])),
            ("lips", serde_json::json!([[0, 1], [1, 3]])),
            ("hinge", serde_json::json!([1, 2])),
            ("eyes", serde_json::json!([])),
            ("bite", serde_json::json!("wide")),
            ("fitted", serde_json::json!([1.0, 2.0, 1e12])),
        ] {
            let mut v = good.clone();
            v[key] = value;
            assert!(Spec::read(&v).is_none(), "{key}");
        }
    }
}
