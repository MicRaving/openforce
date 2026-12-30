// SPDX-License-Identifier: GPL-3.0-or-later
//! World ambience: the environment collection of `SndEnvSounds.lua` and the object loops of
//! `DrwSound.lua` (`docs/spec/SOUND-01.md` SOUND-01-9).
//!
//! `SndEnvSounds.lua` binds each **landscape texture** to one of five categories
//! (`AttachTexture("landscape_island_002_grassD", "grass")`) and then attaches stems to a
//! category with a volume and a probability (`AttachSound(stem, volume, probability, codec,
//! category)`). The rows named `atmo_<category>_loop_*` are ordinary rows of that list: the engine
//! draws them like the birds and plays each once through (SOUND-01-54), so the wind comes and
//! goes. A category without rows (`stone`, `unknown`) is silence, not a substitute.
//!
//! `water`, `swamp`, `lava` and the `object_*` loops are `DrwSound.lua` cues with `Atmo = 1`;
//! they play at the place of the water body or the burning object.
//!
//! The collection's rows (each `AttachSound` with its probability and codec) run on the engine's own tick (`0x00575160`, `0x00574E90`): every
//! [`UPDATE_SECONDS`] the node picks one of its category's rows by the engine's LCG
//! ([`EnvLcg`], `0x00573CB0`'s step) and rolls `roll01 * 100 < probability * share`, where
//! `share = count * 100 / nodes` is the node's share of the terrain (`0x00574DD0`). The engine's
//! counts are the triangles drawn in the frame (`0x007ABBC0`: cleared by `0x007AAC60`, added by
//! `0x007AACC0`), so the share follows the terrain in view (`SOUND-01-59`); [`AmbienceNodes`]
//! takes the frame's counts through [`AmbienceNodes::set_frame_counts`], and the map-load shares
//! from [`tile_share`] stand only until the first frame is counted.

use std::collections::BTreeMap;

/// The `DrwSound.lua` cues that are ambience loops at a place.
pub fn place_loop(cue: &str) -> Option<&'static str> {
    match cue.to_ascii_lowercase().as_str() {
        "water" => Some("water"),
        "swamp" => Some("swamp"),
        "lava" => Some("lava"),
        "object_torch" => Some("object_torch"),
        "object_campfire" => Some("object_campfire"),
        "object_obelisk" => Some("object_obelisk"),
        "object_bindstone_on" => Some("object_bindstone_on"),
        _ => None,
    }
}

/// Landscape texture number -> category, from the script's `AttachTexture` calls.
pub fn texture_categories(script: &str) -> BTreeMap<u16, String> {
    let mut out = BTreeMap::new();
    let mut from = 0usize;
    while let Some(rel) = script.get(from..).and_then(|t| t.find("AttachTexture")) {
        let at = from + rel;
        from = at + "AttachTexture".len();
        if commented(script, at) {
            continue;
        }
        let Some(args) = call_args(script, from) else {
            continue;
        };
        let Some((texture, category)) = args.split_once(',') else {
            continue;
        };
        let texture = texture.trim().trim_matches('"').to_ascii_lowercase();
        let category = category.trim().trim_matches('"').to_ascii_lowercase();
        let Some(number) = texture
            .strip_prefix("landscape_island_")
            .and_then(|rest| rest.get(..3))
            .and_then(|n| n.parse::<u16>().ok())
        else {
            continue;
        };
        out.entry(number).or_insert(category);
    }
    out
}

/// The snow gust whose recording holds a two-note chime (SOUND-01-CHIME, ours: never played).
const CHIME_WIND: &str = "atmo_snow_one_wind_34";
/// The clean gust its rows play instead, so the snow's wind stays as frequent as before.
const CLEAN_WIND: &str = "atmo_snow_one_wind_33";

/// What `SndEnvSounds.lua` declares: the texture-to-category table and the `AttachSound` rows.
///
/// A corpus holds the declarative source; a retail install ships the script **only inside its
/// paks, compiled** (a Lua 4.0 chunk), so a text scan of those bytes finds nothing and the map's
/// ambience (wind loops, birds, the one-shots) is silent. [`EnvScript::parse`] takes either form:
/// the text is scanned as before and a compiled chunk is run against a recording host that
/// captures the same `AttachTexture` / `AttachSound` calls (the way the stream library reads
/// `SndTracks.lua`).
#[derive(Clone, Debug, Default, PartialEq)]
pub struct EnvScript {
    /// Landscape texture number -> category.
    pub textures: BTreeMap<u16, String>,
    /// The `AttachSound` rows, in script order.
    pub sounds: Vec<EnvSound>,
}

impl EnvScript {
    /// Read the script from its bytes: source text or a compiled chunk.
    pub fn parse(bytes: &[u8]) -> Self {
        let mut script = if bytes.starts_with(&sf_lua::bytecode::SIGNATURE) {
            Self::from_run(bytes, sf_audio::ScriptFlags::platinum())
        } else {
            let text = String::from_utf8_lossy(bytes);
            Self {
                textures: texture_categories(&text),
                sounds: attach_sounds(&text),
            }
        };
        for sound in &mut script.sounds {
            if sound.stem.eq_ignore_ascii_case(CHIME_WIND) {
                sound.stem = CLEAN_WIND.to_string();
            }
        }
        script
    }

    /// Run the script with a host that records the collection's calls. A chunk that fails keeps
    /// what it recorded and says why on stderr. The add-on globals are set first, as the sound
    /// system's constructor does (`0x005BDDD0`): five blocks of the script ask for them, 76 of its
    /// 240 rows.
    fn from_run(bytes: &[u8], flags: sf_audio::ScriptFlags) -> Self {
        use sf_lua::{State, Table, Value};
        use std::cell::RefCell;
        use std::rc::Rc;

        let recorded = Rc::new(RefCell::new(Self::default()));
        let mut st = State::new();
        sf_lua::install(&mut st);
        let text = |args: &[Value], at: usize| -> String {
            args.get(at)
                .and_then(crate::system::lua_text)
                .unwrap_or_default()
        };
        let number = |args: &[Value], at: usize| -> f32 {
            args.get(at).and_then(Value::as_number).unwrap_or(0.0) as f32
        };

        // `EnvSoundCol:AttachTexture(texture, category)`: a method call, so `args[0]` is the table.
        let collection = Table::shared();
        {
            let host = Rc::clone(&recorded);
            let attach_texture = crate::system::native("AttachTexture", move |_, args| {
                let texture = text(args, 1).to_ascii_lowercase();
                let category = text(args, 2).to_ascii_lowercase();
                let number = texture
                    .strip_prefix("landscape_island_")
                    .and_then(|rest| rest.get(..3))
                    .and_then(|n| n.parse::<u16>().ok());
                if let Some(number) = number {
                    host.borrow_mut().textures.entry(number).or_insert(category);
                }
                Ok(Vec::new())
            });
            let host = Rc::clone(&recorded);
            let attach_sound = crate::system::native("AttachSound", move |_, args| {
                let stem = text(args, 1).to_ascii_lowercase();
                if !stem.is_empty() {
                    host.borrow_mut().sounds.push(EnvSound {
                        stem,
                        volume: number(args, 2),
                        probability: number(args, 3),
                        codec: number(args, 4) as u8,
                        category: text(args, 5).to_ascii_lowercase(),
                    });
                }
                Ok(Vec::new())
            });
            let nothing = |name: &str| crate::system::native(name, |_, _| Ok(Vec::new()));
            let mut table = collection.borrow_mut();
            for (name, function) in [
                ("AttachTexture", attach_texture),
                ("AttachSound", attach_sound),
                ("Reset", nothing("Reset")),
            ] {
                let _ = table.raw_set(Value::str(name), function);
            }
        }
        // `EnvSoundMgr:SetUpdateTimer(..)` / `SetMasterVolume(..)`: the engine's own constants are
        // [`UPDATE_SECONDS`] and [`MASTER_VOLUME`], so the manager's calls are accepted and ignored.
        let manager = Table::shared();
        {
            let mut table = manager.borrow_mut();
            for name in ["SetUpdateTimer", "SetMasterVolume"] {
                let _ = table.raw_set(
                    Value::str(name),
                    crate::system::native(name, |_, _| Ok(Vec::new())),
                );
            }
        }
        st.set_global("EnvSoundCol", Value::Table(collection));
        st.set_global("EnvSoundMgr", Value::Table(manager));
        crate::system::set_addon_globals(&mut st, flags);
        let name = "script/sndenvsounds.lua";
        let ran = if bytes.starts_with(&sf_lua::bytecode::SIGNATURE) {
            sf_lua::run_bytecode(&mut st, name, bytes)
        } else {
            sf_lua::run(&mut st, name, bytes)
        };
        if let Err(e) = ran {
            eprintln!(
                "sound: script/sndenvsounds.lua: {} (the ambience keeps the rows it recorded)",
                e.message
            );
        }
        drop(st);
        let out = recorded.borrow().clone();
        out
    }
}

/// One `AttachSound` row.
#[derive(Clone, Debug, PartialEq)]
pub struct EnvSound {
    pub stem: String,
    pub volume: f32,
    pub probability: f32,
    pub codec: u8,
    pub category: String,
}

/// The `EnvSoundMgr` tick's declared interval in seconds (`SndEnvSounds.lua:2`:
/// `EnvSoundMgr:SetUpdateTimer(0.1)`). The engine's `0x00575160` adds the frame time to an
/// accumulator and fires when it reaches this value, then resets the accumulator to 0.
pub const UPDATE_SECONDS: f32 = 0.1;

/// The `EnvSoundMgr` master volume (`SndEnvSounds.lua:3`: `EnvSoundMgr:SetMasterVolume(2.0)`),
/// stored at `+8`; the per-row gain is scaled by it (`0x00574E90`).
pub const MASTER_VOLUME: f32 = 2.0;

/// The distance constant of the one-shot gain (`0x00574E90`: `share / 70.0`) - the engine's own
/// divisor in the volume expression, the same `70` as the standard-camera `FallOffMax`.
pub const GAIN_DISTANCE: f32 = 70.0;

/// The engine's linear congruential step, the one both the row pick (`0x00573CB0`) and the
/// one-shot roll (`0x00574DD0`) use:
///
/// ```text
/// seed = seed * 0x41C64E6D + 0x00BC614E   (12345678, the addend in both functions)
/// draw = (seed >> 16) & 0x7FFF
/// ```
///
/// The two callers keep **their own** seed (`+0x10` of the animation-walk picker, `+0x28` of the
/// sound system), so a schedule holds two of these. A seed is presentation state: nothing here
/// reaches the sim's RNG.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct EnvLcg {
    seed: u32,
}

impl EnvLcg {
    /// A stream from `seed` (the engine's initial values are not shipped data; the caller
    /// derives them once per map, so a run repeats).
    pub const fn new(seed: u32) -> Self {
        Self { seed }
    }

    /// The engine's step, returning the 15-bit draw.
    pub fn step(&mut self) -> u16 {
        self.seed = self
            .seed
            .wrapping_mul(0x41C6_4E6D)
            .wrapping_add(0x00BC_614E);
        ((self.seed >> 16) & 0x7FFF) as u16
    }

    /// `((seed >> 16) & 0x7fff) / 32767`, the `roll01` of the probability test.
    pub fn roll01(&mut self) -> f32 {
        f32::from(self.step()) / 32767.0
    }

    /// A uniform float in `[0, 1)`, the codec's `Eng_Animation_LocalAnimWalkRand` draws (the
    /// engine's own generator behind it is not read; the stream is the caller's).
    pub fn unit(&mut self) -> f32 {
        f32::from(self.step()) / 32768.0
    }
}

/// The share `0x00574DD0` computes for a node: `count * 100 / nodes` (`0x00574E05`,
/// `0x00574E1D`), evaluated on our terrain as the category's **tile share** - the cells whose
/// landscape maps to `category` over every cell that carries one.
///
/// The engine's `count` is its ambient node's field (`+0x28`, gated above zero by the tick at
/// `0x005751E0`) and `nodes` is the terrain container's element count (`0x007AAC50`); a node
/// therefore holds a percentage of the terrain, and the sum over the nodes is 100. Our grid has
/// no per-node count, so a category's cells stand in for its node's count - the reading the
/// spec's trace plan calls the "tiles of the category over the ambient container's size" case.
/// `0` for a category the map does not carry (no node, no one-shot).
pub fn tile_share(weights: &[(String, u32)], category: &str) -> f32 {
    let total: u64 = weights.iter().map(|(_, w)| u64::from(*w)).sum();
    let own: u64 = weights
        .iter()
        .filter(|(c, _)| c.eq_ignore_ascii_case(category.trim()))
        .map(|(_, w)| u64::from(*w))
        .sum();
    if total == 0 || own == 0 {
        0.0
    } else {
        own as f32 * 100.0 / total as f32
    }
}

/// An `AttachSound` row's codec byte (`0x00574E90`, the flags word at row `+0x18`, read back by
/// `0x00573DB0`; the same bit table is in the rewrite's `DescribeEnvironmentalAudioCodec`):
///
/// * bit 0 (`1`): the volume carries a further random factor;
/// * bit 1 (`2`): the pan is random, else centred (`0.5`);
/// * bit 2 (`4`): the row plays only on the night side, and a row **without** it only on the day
///   side (`0x00574E90` flips its angle test on the bit, SOUND-01-54).
///
/// Values `0..=7` are the shipped vocabulary; a byte above that is unknown (not silently a
/// day-only, non-random rule).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct EnvCodec {
    pub raw: u8,
}

impl EnvCodec {
    /// Whether the byte is one the script's comments define (`0..=7`).
    pub const fn known(self) -> bool {
        self.raw <= 7
    }

    /// Bit 0: a further random factor on the volume.
    pub const fn random_volume(self) -> bool {
        self.raw & 1 != 0
    }

    /// Bit 1: a random pan, else centred.
    pub const fn random_pan(self) -> bool {
        self.raw & 2 != 0
    }

    /// Bit 2: night-only; a row without it is day-only.
    pub const fn night_only(self) -> bool {
        self.raw & 4 != 0
    }
}

impl EnvSound {
    /// The row's codec byte as its flags.
    pub const fn codec_info(&self) -> EnvCodec {
        EnvCodec { raw: self.codec }
    }
}

/// The engine's one-shot probability test (`0x00574DD0`), verbatim:
///
/// ```text
/// roll01 * 100.0 < probability * share
/// ```
///
/// where `roll01` is the engine's LCG draw in `[0, 1)` (`(seed >> 16) & 0x7fff) / 32767` with
/// `seed = seed * 0x41C64E6D + 0xe`) and `share = zone_value * 100 / total`, the two counts the
/// engine reads at the zone's `+0x14` and (`FUN_007AAC50`). **Those two counts are not pinned**
/// (see `SOUND-01-9`), so the caller supplies `share`; the arithmetic is the engine's.
pub fn one_shot_plays(probability: f32, share: f32, roll01: f32) -> bool {
    roll01 * 100.0 < probability * share
}

/// The engine's one-shot gain (`0x00574E90`):
///
/// ```text
/// gain = master * (random ? r : 1.0) * volume * (share / 70.0)
/// ```
///
/// `random` is drawn only when the row's codec bit 0 is set. `share` is the same count ratio
/// [`one_shot_plays`] takes.
pub fn one_shot_gain(
    master: f32,
    volume: f32,
    share: f32,
    random: f32,
    random_volume: bool,
) -> f32 {
    let r = if random_volume { random } else { 1.0 };
    master * r * volume * (share / GAIN_DISTANCE)
}

/// One one-shot the schedule fires: the cue, its gain and its pan (`-1` left .. `+1` right; the
/// engine's `AIL_set_sample_volume_pan` takes `0..1`, recentred here for the mixer).
#[derive(Clone, Debug, PartialEq)]
pub struct EnvOneShot {
    pub cue: String,
    pub gain: f32,
    pub pan: f32,
}

/// The environment collection's one-shot node of one landscape category, on the engine's tick
/// (`0x00575160`): every [`UPDATE_SECONDS`] it picks one of the category's `AttachSound` rows
/// with [`EnvLcg`] (`0x00573CB0`'s step) and rolls the row's probability against the node's
/// share (`0x00574DD0`), then plays the row 2-D at the engine's gain and pan (`0x00574E90`).
///
/// A row whose codec bit 2 is set is heard only at night (`night`), any other only by day; its
/// roll is still drawn, as the engine rolls before its angle test.
#[derive(Clone, Debug)]
pub struct OneShotSchedule {
    rows: Vec<EnvSound>,
    share: f32,
    /// `0x00573CB0`'s seed (`+0x10`): which row of the category a tick picks.
    pick: EnvLcg,
    /// `0x00574DD0`'s seed (`+0x28`): the probability roll.
    roll: EnvLcg,
    /// The codec's random draws (bit 0's volume factor, bit 1's pan); the engine's own
    /// generator behind `Eng_Animation_LocalAnimWalkRand` is not read, so this is its stream.
    codec: EnvLcg,
    /// The frame-time accumulator the tick drains in [`UPDATE_SECONDS`] steps.
    elapsed: f32,
}

impl OneShotSchedule {
    /// A schedule over a category's `AttachSound` rows and the category's terrain share
    /// ([`tile_share`]). The seed comes from the caller (the map's category), so a run repeats;
    /// nothing here reaches the sim.
    pub fn new(rows: &[EnvSound], share: f32, seed: u64) -> Self {
        let mut order: Vec<EnvSound> = rows.to_vec();
        // The engine's collection is a `map<category, vector<row>>` in `AttachSound` order; our
        // caller already filters the category, and keeping the script's order keeps the pick's
        // index stable across runs.
        order.shrink_to_fit();
        Self {
            rows: order,
            share: if share.is_finite() {
                share.max(0.0)
            } else {
                0.0
            },
            pick: EnvLcg::new(seed as u32),
            roll: EnvLcg::new((seed >> 32) as u32),
            codec: EnvLcg::new((seed as u32) ^ 0x00BC_614E),
            elapsed: 0.0,
        }
    }

    /// How many rows the category has.
    pub fn sources(&self) -> usize {
        self.rows.len()
    }

    /// The share the tick rolls against (`0` when the map carries none of the category).
    pub fn share(&self) -> f32 {
        self.share
    }

    /// Whether the schedule has no source at all.
    pub fn is_empty(&self) -> bool {
        self.rows.is_empty()
    }

    /// Advance by `dt` seconds and return the one-shots the node fires, in the order the ticks
    /// fall. A tick at most one row is picked and rolled.
    pub fn tick(&mut self, dt: f32, night: bool) -> Vec<EnvOneShot> {
        let mut out = Vec::new();
        if !dt.is_finite() || dt <= 0.0 {
            return out;
        }
        self.elapsed += dt;
        while self.elapsed >= UPDATE_SECONDS {
            self.elapsed -= UPDATE_SECONDS;
            let Some(shot) = self.step(night) else {
                continue;
            };
            out.push(shot);
        }
        out
    }

    /// One `EnvSoundMgr` tick: the row pick, the probability roll and the row's playback.
    fn step(&mut self, night: bool) -> Option<EnvOneShot> {
        step_rows(
            &self.rows,
            self.share,
            &mut self.pick,
            &mut self.roll,
            &mut self.codec,
            night,
        )
    }
}

/// One node's tick (`0x00574E90`): pick one of `rows` with the manager's `pick` stream
/// (`0x00573CB0`), roll its probability against `share` with the `roll` stream (`0x00574DD0`),
/// then play it at the gain and pan `0x00574E90` computes. The streams belong to the caller, so
/// every node of a map advances one pair in the terrain's order (the engine's manager fields
/// `+0x10` and `+0x28`), not one pair per node.
fn step_rows(
    rows: &[EnvSound],
    share: f32,
    pick: &mut EnvLcg,
    roll: &mut EnvLcg,
    codec_stream: &mut EnvLcg,
    night: bool,
) -> Option<EnvOneShot> {
    if rows.is_empty() || share <= 0.0 {
        return None;
    }
    // `0x00573CB0`: `index = step() % count` over the category's rows.
    let index = usize::from(pick.step()) % rows.len();
    let row = rows.get(index)?;
    // `0x00574DD0`: `roll01 * 100 < probability * share`.
    if !one_shot_plays(row.probability, share, roll.roll01()) {
        return None;
    }
    let codec = row.codec_info();
    // `0x00574E90`'s angle test: the rows with codec bit 2 are heard only at night, the rows
    // without it only by day.
    if codec.night_only() != night {
        return None;
    }
    let random = if codec.random_volume() {
        codec_stream.unit()
    } else {
        1.0
    };
    let pan = if codec.random_pan() {
        codec_stream.unit().mul_add(2.0, -1.0)
    } else {
        0.0
    };
    Some(EnvOneShot {
        cue: row.stem.clone(),
        gain: one_shot_gain(
            MASTER_VOLUME,
            row.volume,
            share,
            random,
            codec.random_volume(),
        ),
        pan,
    })
}

/// The map's ambience nodes: one per **landscape** sound block (`0x00575160` walks the terrain's
/// map of blocks and ticks each), not one per `SndEnvSounds.lua` category. Several landscapes
/// share a category (numbers 2, 3, 4, 5, 6, 15 and 22 are all `grass`), so a category that covers
/// several landscapes rolls once per block. A block's share is its triangle count in the frame
/// over the frame's total (`0x00574DD0`: `count * 100 / total`, both filled per drawn frame by
/// `0x007AAC60`/`0x007AACC0`), so it follows the terrain in view (`SOUND-01-59`); until the first
/// frame's counts arrive the share is the map-load ground share. Every block advances the
/// manager's one pick/roll pair in landscape order.
///
/// The engine's block key is the landscape texture the terrain loader made the block for
/// (`0x008A34F0`); ours keys by the landscape texture number the block's category was resolved
/// from. A node with no one-shot row is silent but still counts in the denominator.
#[derive(Clone, Debug)]
pub struct AmbienceNodes {
    nodes: Vec<Node>,
    pick: EnvLcg,
    roll: EnvLcg,
    codec: EnvLcg,
    elapsed: f32,
}

#[derive(Clone, Debug)]
struct Node {
    /// The landscape texture number the block stands on.
    landscape: u16,
    category: String,
    rows: Vec<EnvSound>,
    /// The block's ground samples over the map's, in percent.
    share: f32,
}

impl AmbienceNodes {
    /// The map's nodes from its per-landscape weights `(landscape, category, ground samples)`
    /// and the script's `AttachSound` rows. The share denominator is every land sample the map
    /// carries, so the nodes' shares add up to 100. The seed is the map's (never the sim's RNG).
    pub fn new(weights: &[(u16, String, u32)], sounds: &[EnvSound], seed: u64) -> Self {
        let total: u64 = weights.iter().map(|(_, _, w)| u64::from(*w)).sum();
        let mut by_landscape: BTreeMap<u16, (&String, u64)> = BTreeMap::new();
        for (landscape, category, weight) in weights {
            let entry = by_landscape.entry(*landscape).or_insert((category, 0));
            entry.1 += u64::from(*weight);
        }
        let nodes: Vec<Node> = by_landscape
            .into_iter()
            .filter_map(|(landscape, (category, own))| {
                let rows: Vec<EnvSound> = sounds
                    .iter()
                    .filter(|row| row.category.eq_ignore_ascii_case(category))
                    .cloned()
                    .collect();
                let share = if total == 0 {
                    0.0
                } else {
                    own as f32 * 100.0 / total as f32
                };
                (share > 0.0 && !rows.is_empty()).then_some(Node {
                    landscape,
                    category: category.clone(),
                    rows,
                    share,
                })
            })
            .collect();
        Self {
            nodes,
            pick: EnvLcg::new(seed as u32),
            roll: EnvLcg::new((seed >> 32) as u32),
            codec: EnvLcg::new((seed as u32) ^ 0x00BC_614E),
            elapsed: 0.0,
        }
    }

    /// How many blocks roll (a block whose category has no one-shot row does not).
    pub fn nodes(&self) -> usize {
        self.nodes.len()
    }

    /// How many rows the nodes share in all.
    pub fn sources(&self) -> usize {
        self.nodes.iter().map(|n| n.rows.len()).sum()
    }

    /// Whether no block has a one-shot row.
    pub fn is_empty(&self) -> bool {
        self.nodes.is_empty()
    }

    /// The landscape numbers that roll, in order.
    pub fn landscapes(&self) -> impl Iterator<Item = u16> + '_ {
        self.nodes.iter().map(|n| n.landscape)
    }

    /// The share of `category` over all its blocks, in percent (the sum of the blocks' shares).
    pub fn share_of(&self, category: &str) -> f32 {
        self.nodes
            .iter()
            .filter(|n| n.category.eq_ignore_ascii_case(category.trim()))
            .map(|n| n.share)
            .sum()
    }

    /// Replace every block's share with the frame's counts, in percent of their sum
    /// (`0x00574DD0`): `count * 100 / total` over `counts`, which carries every landscape the
    /// drawn blocks named, with or without a node. A block not counted this frame has share 0
    /// and cannot fire; with no counts at all every share is 0.
    pub fn set_frame_counts(&mut self, counts: &[(u16, u32)]) {
        let total: u64 = counts.iter().map(|(_, c)| u64::from(*c)).sum();
        for node in &mut self.nodes {
            let own: u64 = counts
                .iter()
                .filter(|(landscape, _)| *landscape == node.landscape)
                .map(|(_, c)| u64::from(*c))
                .sum();
            node.share = if total == 0 || own == 0 {
                0.0
            } else {
                own as f32 * 100.0 / total as f32
            };
        }
    }

    /// Whether [`AmbienceNodes::tick`] with `dt` seconds reaches its next tick (the 0.1 s
    /// accumulator), so the caller counts the frame's terrain only when a tick will use it.
    pub fn due(&self, dt: f32) -> bool {
        dt.is_finite() && dt > 0.0 && self.elapsed + dt >= UPDATE_SECONDS
    }

    /// Advance by `dt` seconds and return the one-shots the blocks fire, in tick order and, in
    /// one tick, in landscape order. Each block picks and rolls at most one row per tick.
    pub fn tick(&mut self, dt: f32, night: bool) -> Vec<EnvOneShot> {
        let mut out = Vec::new();
        if !dt.is_finite() || dt <= 0.0 {
            return out;
        }
        self.elapsed += dt;
        while self.elapsed >= UPDATE_SECONDS {
            self.elapsed -= UPDATE_SECONDS;
            for node in &self.nodes {
                if let Some(shot) = step_rows(
                    &node.rows,
                    node.share,
                    &mut self.pick,
                    &mut self.roll,
                    &mut self.codec,
                    night,
                ) {
                    out.push(shot);
                }
            }
        }
        out
    }
}

/// The map's terrain sound table for the frame's counts (`SOUND-01-59`): the texture slots each
/// tile entry names in bytes 0..2 (`0x008A4AA0`: a 2x2 overlay block ORs the slots of its nine
/// tiles' records into one mask), and chunk 4's slot -> landscape number table (63 bytes, the
/// key the terrain loader made each sound block for, `0x008A34F0`).
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct TerrainSlots {
    /// Per tile id, the nonzero slot numbers of entry bytes 0..2, once each.
    by_tile: Vec<Vec<u8>>,
    /// Chunk 4's slot -> landscape number table.
    numbers: Vec<u8>,
}

impl TerrainSlots {
    /// The table of a map from chunk 4's `numbers` (its first 63 bytes) and each tile entry's
    /// bytes.
    pub fn new(numbers: &[u8], entry_of: impl Fn(u8) -> [u8; 14]) -> Self {
        let numbers: Vec<u8> = numbers.iter().take(63).copied().collect();
        let by_tile = (0u8..=u8::MAX)
            .map(|tile| {
                let entry = entry_of(tile);
                let mut slots = Vec::new();
                for &slot in entry.get(..3).unwrap_or(&[]) {
                    if slot != 0
                        && numbers.get(usize::from(slot)).is_some_and(|n| *n != 0)
                        && !slots.contains(&slot)
                    {
                        slots.push(slot);
                    }
                }
                slots
            })
            .collect();
        Self { by_tile, numbers }
    }

    /// The landscape number a texture slot stands for, `None` for a zero or out-of-range slot.
    pub fn landscape_of(&self, slot: u8) -> Option<u16> {
        let n = *self.numbers.get(usize::from(slot))?;
        (slot != 0 && n != 0).then_some(u16::from(n))
    }

    /// The slots tile `tile` names in bytes 0..2, once each (empty for a tile with none).
    pub fn slots_of(&self, tile: u8) -> &[u8] {
        self.by_tile
            .get(usize::from(tile))
            .map_or(&[], Vec::as_slice)
    }

    /// Whether the table was built at all (an empty one keeps the map-load shares).
    pub fn is_empty(&self) -> bool {
        self.by_tile.is_empty() || self.numbers.is_empty()
    }
}

/// The script's `AttachSound(stem, volume, probability, codec, category)` rows.
pub fn attach_sounds(script: &str) -> Vec<EnvSound> {
    let mut out = Vec::new();
    let mut from = 0usize;
    while let Some(rel) = script.get(from..).and_then(|t| t.find("AttachSound")) {
        let at = from + rel;
        from = at + "AttachSound".len();
        if commented(script, at) {
            continue;
        }
        let Some(args) = call_args(script, from) else {
            continue;
        };
        let fields: Vec<&str> = args.split(',').map(str::trim).collect();
        let (Some(stem), Some(volume), Some(probability), Some(codec), Some(category)) = (
            fields.first(),
            fields.get(1),
            fields.get(2),
            fields.get(3),
            fields.get(4),
        ) else {
            continue;
        };
        let stem = stem.trim_matches('"').to_ascii_lowercase();
        if stem.is_empty() {
            continue;
        }
        let number = |s: &str| s.trim().parse::<f32>().unwrap_or(0.0);
        out.push(EnvSound {
            stem,
            volume: number(volume),
            probability: number(probability),
            codec: codec.parse::<u8>().unwrap_or(0),
            category: category.trim_matches('"').to_ascii_lowercase(),
        });
    }
    out
}

/// Whether the position starts inside a `--` comment line.
fn commented(text: &str, at: usize) -> bool {
    let line_start = text
        .get(..at)
        .and_then(|t| t.rfind('\n'))
        .map_or(0, |i| i + 1);
    text.get(line_start..at)
        .is_some_and(|prefix| prefix.contains("--"))
}

/// The text between the `(` at or after `from` and its matching `)`.
fn call_args(script: &str, from: usize) -> Option<&str> {
    let rest = script.get(from..)?;
    let open = rest.find('(')?;
    let inner = rest.get(open + 1..)?;
    let mut quoted = false;
    for (i, c) in inner.char_indices() {
        match c {
            '"' => quoted = !quoted,
            ')' if !quoted => return inner.get(..i),
            _ => {}
        }
    }
    None
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::indexing_slicing)]
mod tests {
    use super::*;

    /// SOUND-01-CHIME: the gust with the two-note chime is never scheduled; its row stays and
    /// plays the clean recording.
    #[test]
    fn the_chime_in_the_snow_wind_is_never_scheduled() {
        let script = EnvScript::parse(
            b"EnvSoundCol:AttachSound(\"atmo_snow_one_wind_34\", 0.8, 0.4, 3, \"snow\")",
        );
        assert_eq!(script.sounds.len(), 1);
        assert_eq!(script.sounds[0].stem, "atmo_snow_one_wind_33");
        assert_eq!(script.sounds[0].probability, 0.4);
    }

    /// SOUND-01-58: a script that is run (the paks' compiled copy) sees the add-on globals, so its
    /// add-on rows are there; without the add-ons the global is not set at all (Lua 4.0 takes 0
    /// for true).
    #[test]
    fn a_run_script_attaches_the_add_ons_rows_when_they_are_installed() {
        use sf_audio::ScriptFlags;
        let script = b"EnvSoundCol:AttachSound(\"bird\", 1, 0.3, 3, \"grass\")\n\
            if SndAddonInstalled then\n\
            EnvSoundCol:AttachSound(\"wolf\", 1, 0.3, 7, \"grass\")\n\
            end\n\
            if SndAddon2Installed then\n\
            EnvSoundCol:AttachSound(\"frog\", 1, 0.3, 7, \"grass\")\n\
            end\n";
        let rows = |flags| -> Vec<String> {
            EnvScript::from_run(script, flags)
                .sounds
                .into_iter()
                .map(|s| s.stem)
                .collect()
        };
        assert_eq!(rows(ScriptFlags::platinum()), ["bird", "wolf", "frog"]);
        assert_eq!(rows(ScriptFlags::none()), ["bird"]);
    }

    const SCRIPT: &str = r#"
EnvSoundCol:AttachTexture("landscape_island_002_grassD", "grass")
EnvSoundCol:AttachTexture("landscape_island_019_snowD", "snow")
EnvSoundCol:AttachSound("atmo_snow_loop_wind", 0.8, 0.3, 0, "snow")
EnvSoundCol:AttachSound("atmo_snow_one_bird_01", 1, 0.3, 3, "snow")
"#;

    #[test]
    fn the_texture_table_names_the_category_of_a_landscape_number() {
        let t = texture_categories(SCRIPT);
        assert_eq!(t.get(&2).map(String::as_str), Some("grass"));
        assert_eq!(t.get(&19).map(String::as_str), Some("snow"));
    }

    #[test]
    fn the_attached_sounds_keep_their_volume_probability_and_codec() {
        let a = attach_sounds(SCRIPT);
        assert_eq!(a.len(), 2);
        assert_eq!(a[0].stem, "atmo_snow_loop_wind");
        assert_eq!(a[0].volume, 0.8);
        assert_eq!(a[0].codec, 0);
        assert_eq!(a[1].category, "snow");
    }

    /// The codec bits the engine reads (`0x00574E90`'s flag test) and the rewrite's table agree:
    /// bit 0 random volume, bit 1 random pan, bit 2 night-only; `0..=7` known.
    #[test]
    fn the_codec_bits_are_the_engines() {
        for raw in 0..=7u8 {
            let c = EnvCodec { raw };
            assert!(c.known(), "{raw}");
            assert_eq!(c.random_volume(), raw & 1 != 0, "{raw}");
            assert_eq!(c.random_pan(), raw & 2 != 0, "{raw}");
            assert_eq!(c.night_only(), raw & 4 != 0, "{raw}");
        }
        assert!(!EnvCodec { raw: 8 }.known());
        // The shipped rows: `atmo_snow_loop_wind` codec 0, the birds' night pair codec 7.
        let a = attach_sounds(SCRIPT);
        assert!(!a[0].codec_info().random_volume() && !a[0].codec_info().night_only());
        assert_eq!(a[1].codec_info(), EnvCodec { raw: 3 });
        assert!(a[1].codec_info().random_volume() && a[1].codec_info().random_pan());
    }

    /// The engine's two arithmetic expressions (`0x00574DD0`/`0x00574E90`).
    #[test]
    fn the_one_shot_probability_and_gain_are_the_engines() {
        // A full zone share and probability 1 plays on every draw; probability 0 never.
        assert!(one_shot_plays(1.0, 100.0, 0.999));
        assert!(!one_shot_plays(0.0, 100.0, 0.0));
        // The boundary: roll * 100 == probability * share does not play (strict `<`).
        assert!(!one_shot_plays(0.5, 100.0, 0.5));
        assert!(one_shot_plays(0.5, 100.0, 0.4999));
        // A ten-percent zone: only one draw in ten.
        assert!(!one_shot_plays(1.0, 10.0, 0.5));
        assert!(one_shot_plays(1.0, 10.0, 0.05));
        // Gain: master * volume * share / 70, with the codec's random factor.
        assert!((one_shot_gain(2.0, 1.0, 70.0, 0.5, false) - 2.0).abs() < 1e-6);
        assert!((one_shot_gain(2.0, 1.0, 70.0, 0.5, true) - 1.0).abs() < 1e-6);
        assert!((one_shot_gain(2.0, 0.5, 70.0, 0.0, false) - 1.0).abs() < 1e-6);
    }

    fn row(stem: &str, volume: f32, codec: u8) -> EnvSound {
        EnvSound {
            stem: stem.to_string(),
            volume,
            probability: 0.3,
            codec,
            category: "desert".to_string(),
        }
    }

    /// The engine's LCG step (`0x00573CB0`, `0x00574DD0`): `seed * 0x41C64E6D + 0xBC614E`,
    /// `(seed >> 16) & 0x7fff`. Hand-computed from seed 0.
    #[test]
    fn the_lcg_steps_like_the_engines() {
        let mut lcg = EnvLcg::new(0);
        assert_eq!(
            [lcg.step(), lcg.step(), lcg.step(), lcg.step(), lcg.step()],
            [188, 18155, 5652, 30160, 17004]
        );
        // The roll is the draw over 32767, the engine's `((seed >> 16) & 0x7fff) / 32767`.
        let mut again = EnvLcg::new(0);
        assert!((again.roll01() - 188.0 / 32767.0).abs() < 1e-9);
        // Two streams with the same seed repeat; different seeds differ.
        let mut a = EnvLcg::new(0x51A0_0027);
        let mut b = EnvLcg::new(0x51A0_0027);
        let mut c = EnvLcg::new(0x51A0_0028);
        assert_eq!((a.step(), a.step()), (b.step(), b.step()));
        assert_ne!(a.step(), c.step());
    }

    /// The node's share is the category's tile share of the ground the map carries
    /// (`0x00574DD0`: `count * 100 / nodes`), and a category the map does not carry has none.
    #[test]
    fn the_share_is_the_categories_tile_share() {
        let weights = [
            ("desert".to_string(), 300u32),
            ("grass".to_string(), 600),
            ("stone".to_string(), 100),
        ];
        assert!((tile_share(&weights, "desert") - 30.0).abs() < 1e-4);
        assert!((tile_share(&weights, "grass") - 60.0).abs() < 1e-4);
        assert!((tile_share(&weights, "DESERT") - 30.0).abs() < 1e-4);
        assert_eq!(tile_share(&weights, "snow"), 0.0);
        assert_eq!(tile_share(&[], "desert"), 0.0);
    }

    /// The engine's tick: every `0.1 s` the node picks a row by the LCG and plays it when
    /// `roll01 * 100 < probability * share`; the row pick is the LCG's draw modulo the count.
    #[test]
    fn the_tick_picks_a_row_and_rolls_the_share() {
        let rows = [
            row("atmo_desert_one_bird_01", 1.0, 0),
            row("atmo_desert_one_bird_02", 1.0, 0),
            row("atmo_desert_one_snake_01", 0.6, 0),
        ];
        // A full share and probability 1 plays on every tick; the rows come in pick order.
        let full: Vec<EnvSound> = rows
            .iter()
            .map(|r| EnvSound {
                probability: 1.0,
                ..r.clone()
            })
            .collect();
        let mut schedule = OneShotSchedule::new(&full, 100.0, 7);
        let mut picked = Vec::new();
        for _ in 0..9 {
            picked.extend(schedule.tick(0.1, false).into_iter().map(|s| s.cue));
        }
        assert_eq!(picked.len(), 9, "one row per tick");
        // The same picks straight from the pick stream, modulo the row count.
        let mut picks = EnvLcg::new(7);
        let expect: Vec<String> = (0..9)
            .map(|_| {
                let i = usize::from(picks.step()) % full.len();
                full[i].stem.clone()
            })
            .collect();
        assert_eq!(picked, expect);
        // At half the share, roughly half the ticks play (the roll is 0..100).
        let mut half = OneShotSchedule::new(&full, 50.0, 7);
        let mut onsets = 0usize;
        for _ in 0..10_000 {
            onsets += half.tick(0.1, false).len();
        }
        assert!(
            (4_600..=5_400).contains(&onsets),
            "half a share played {onsets} of 10,000 ticks"
        );
        // Probability 0 never plays; a share of 0 (no tile of the category) never plays.
        let mut never = OneShotSchedule::new(
            &[EnvSound {
                probability: 0.0,
                ..rows[0].clone()
            }],
            100.0,
            1,
        );
        assert_eq!(
            (0..1_000)
                .map(|_| never.tick(0.1, false).len())
                .sum::<usize>(),
            0
        );
        let mut absent = OneShotSchedule::new(&rows, 0.0, 1);
        assert_eq!(
            (0..1_000)
                .map(|_| absent.tick(0.1, false).len())
                .sum::<usize>(),
            0
        );
    }

    /// The gain is the engine's expression at the node's share; a codec-0 row keeps its script
    /// volume scaled by `share / 70`, a codec-1 row's draw scales it further.
    #[test]
    fn the_gain_is_the_engine_expression_at_the_share() {
        assert!((one_shot_gain(MASTER_VOLUME, 0.8, 70.0, 0.0, false) - 1.6).abs() < 1e-6);
        assert!((one_shot_gain(MASTER_VOLUME, 0.8, 35.0, 0.5, true) - 0.4).abs() < 1e-6);
        let rows = [row("atmo_desert_one_bird_01", 0.8, 0)];
        let mut schedule = OneShotSchedule::new(&rows, 50.0, 7);
        let mut gains = Vec::new();
        for _ in 0..1_000 {
            for shot in schedule.tick(0.1, false) {
                gains.push(shot.gain);
                assert_eq!(shot.pan, 0.0, "codec 0 centres");
            }
        }
        assert!(!gains.is_empty());
        let want = MASTER_VOLUME * 0.8 * (50.0 / GAIN_DISTANCE);
        assert!(gains.iter().all(|g| (*g - want).abs() < 1e-6), "{gains:?}");
    }

    /// A schedule repeats from its seed, so a scenario's onsets are the same every run.
    #[test]
    fn the_schedule_repeats_from_its_seed() {
        let rows = [
            row("atmo_desert_one_bird_01", 1.0, 3),
            row("atmo_desert_one_snake_01", 0.8, 3),
        ];
        let onsets = |seed: u64| {
            let mut schedule = OneShotSchedule::new(&rows, 40.0, seed);
            (0..2_000)
                .flat_map(|_| schedule.tick(0.1, false))
                .map(|s| s.cue)
                .collect::<Vec<_>>()
        };
        let first = onsets(0x51A0_0027);
        assert!(!first.is_empty());
        assert_eq!(first, onsets(0x51A0_0027));
        assert_ne!(first, onsets(0x51A0_0028));
    }

    /// Codec bit 2 is the night gate: a night-only row fires at night and never by day; codec bit
    /// 1 gives a pan inside the stereo field.
    #[test]
    fn a_night_row_waits_for_the_night_and_a_pan_bit_pans() {
        let rows = [row("atmo_desert_one_coyote_01", 0.8, 7)];
        let mut schedule = OneShotSchedule::new(&rows, 80.0, 11);
        let mut day = 0usize;
        for _ in 0..3_000 {
            day += schedule.tick(0.1, false).len();
        }
        assert_eq!(day, 0, "a night row is silent by day");
        let mut night = 0usize;
        let mut pans = Vec::new();
        for _ in 0..3_000 {
            for shot in schedule.tick(0.1, true) {
                night += 1;
                pans.push(shot.pan);
            }
        }
        assert!(night > 0, "the night row fires at night");
        assert!(
            pans.iter().all(|p| (-1.0..=1.0).contains(p) && *p != 0.0),
            "codec 7 pans: {pans:?}"
        );
    }

    /// The `_loop_` rows of `SndEnvSounds.lua` are drawn like every other row: the wind only by
    /// day, the night bed only at night (SOUND-01-54).
    #[test]
    fn the_loop_rows_are_drawn_like_the_others_each_on_its_side_of_the_day() {
        let rows = [
            row("atmo_desert_loop_wind", 0.5, 0),
            row("atmo_desert_loop_night", 0.8, 4),
            row("atmo_desert_one_bird_01", 1.0, 3),
        ];
        let mut schedule = OneShotSchedule::new(&rows, 50.0, 3);
        assert_eq!(schedule.sources(), 3);
        let mut heard = |night: bool| -> std::collections::BTreeSet<String> {
            (0..3_000)
                .flat_map(|_| schedule.tick(0.1, night))
                .map(|s| s.cue)
                .collect()
        };
        assert_eq!(
            heard(false).into_iter().collect::<Vec<_>>(),
            ["atmo_desert_loop_wind", "atmo_desert_one_bird_01"]
        );
        assert_eq!(
            heard(true).into_iter().collect::<Vec<_>>(),
            ["atmo_desert_loop_night"]
        );
    }

    fn cat_row(stem: &str, category: &str, probability: f32) -> EnvSound {
        EnvSound {
            stem: stem.to_string(),
            volume: 1.0,
            probability,
            codec: 0,
            category: category.to_string(),
        }
    }

    /// The map's blocks are its landscapes, not its categories: two landscapes that attach to
    /// `grass` roll as two nodes, each with its own ground share, while a landscape whose
    /// category has no one-shot row is not a node but still counts in the denominator
    /// (SOUND-01-42).
    #[test]
    fn the_nodes_are_the_landscapes_and_their_shares_are_the_blocks() {
        let weights = [
            (2u16, "grass".to_string(), 300u32),
            (3, "grass".to_string(), 300),
            (19, "snow".to_string(), 300),
            (57, "unknown".to_string(), 100),
        ];
        let sounds = [
            cat_row("atmo_grass_one_bird_01", "grass", 0.3),
            cat_row("atmo_snow_one_crow_01", "snow", 0.3),
            cat_row("atmo_grass_loop_wind", "grass", 0.3),
        ];
        let nodes = AmbienceNodes::new(&weights, &sounds, 7);
        // Landscapes 2, 3 and 19 have rows (grass two each); 57's category has none.
        assert_eq!(nodes.nodes(), 3);
        assert_eq!(nodes.landscapes().collect::<Vec<_>>(), vec![2, 3, 19]);
        assert_eq!(nodes.sources(), 5);
        // The shares are the blocks' ground over every land sample (including 57's).
        assert!((nodes.share_of("grass") - 60.0).abs() < 1e-4);
        assert!((nodes.share_of("snow") - 30.0).abs() < 1e-4);
        assert_eq!(nodes.share_of("unknown"), 0.0);
    }

    /// A category that covers two landscapes gets one pick and one roll per block per tick: one
    /// tick can fire two rows, where the single (map-wide) node could only fire one
    /// (SOUND-01-42).
    #[test]
    fn two_blocks_of_one_category_can_fire_in_the_same_tick() {
        let weights = [
            (2u16, "grass".to_string(), 500u32),
            (3, "grass".to_string(), 500),
        ];
        let sounds = [cat_row("atmo_grass_one_bird_01", "grass", 1.0)];
        let mut nodes = AmbienceNodes::new(&weights, &sounds, 0x51A0_0027);
        let mut double_ticks = 0usize;
        let mut total = 0usize;
        for _ in 0..2_000 {
            let fired = nodes.tick(UPDATE_SECONDS, false).len();
            total += fired;
            if fired > 1 {
                double_ticks += 1;
            }
        }
        assert!(total > 0, "the blocks roll");
        assert!(
            double_ticks > 0,
            "two blocks of one category can fire in one tick"
        );
        // Each block's share is half the map, so the two together keep one onset a tick on
        // average (2 * 0.5) - the split changes the sequence, not the rate.
        let expected = 2_000.0;
        assert!((total as f32 - expected).abs() < 200.0, "{total}");
    }
    /// SOUND-01-59: a block's share is its count in the frame over the frame's total (`0x00574DD0`);
    /// a landscape not drawn this frame has share 0, and one without rows still counts in the
    /// total (the terrain loader made it a block too).
    #[test]
    fn the_frame_counts_set_every_blocks_share() {
        let weights = [
            (2u16, "grass".to_string(), 300u32),
            (3, "grass".to_string(), 300),
            (19, "snow".to_string(), 400),
        ];
        let sounds = [
            cat_row("atmo_grass_one_bird_01", "grass", 0.3),
            cat_row("atmo_snow_one_crow_01", "snow", 0.3),
        ];
        let mut nodes = AmbienceNodes::new(&weights, &sounds, 7);
        // 16 grass triangles of landscape 3 and 8 of landscape 2, 24 of a landscape without a
        // node: snow is not drawn this frame (share 0), though it is half the map.
        nodes.set_frame_counts(&[(2, 8), (3, 16), (57, 24), (19, 0)]);
        assert!(
            (nodes.share_of("grass") - 50.0).abs() < 1e-4,
            "{}",
            nodes.share_of("grass")
        );
        assert_eq!(nodes.share_of("snow"), 0.0);
        // Nothing counted (the view on water or sky): every share is 0 and no tick fires.
        nodes.set_frame_counts(&[]);
        assert_eq!(nodes.share_of("grass"), 0.0);
        assert!(nodes.tick(UPDATE_SECONDS, false).is_empty());
        // due() tells the caller when a tick will use the counts.
        let fresh = AmbienceNodes::new(&weights, &sounds, 7);
        assert!(fresh.due(UPDATE_SECONDS));
        assert!(!fresh.due(0.0) && !fresh.due(f32::NAN));
        assert!(!fresh.due(UPDATE_SECONDS / 2.0));
    }

    /// SOUND-01-59: the table names the slots of a tile's entry bytes 0..2 (zero and a slot
    /// without a landscape skipped), and a slot stands for its landscape number.
    #[test]
    fn the_terrain_table_names_the_slots_and_their_landscapes() {
        let numbers = [0u8, 1, 2, 3, 0, 19];
        let mut entries = [[0u8; 14]; 256];
        entries[7][0] = 2;
        entries[7][1] = 5;
        entries[7][2] = 2;
        entries[8][0] = 4;
        entries[8][1] = 3;
        entries[9][0] = 0;
        let table = TerrainSlots::new(&numbers, |t| entries[usize::from(t)]);
        assert_eq!(table.slots_of(7), &[2, 5]);
        assert_eq!(table.slots_of(8), &[3], "slot 4 has no landscape");
        assert!(table.slots_of(9).is_empty());
        assert_eq!(table.landscape_of(2), Some(2));
        assert_eq!(table.landscape_of(5), Some(19));
        assert_eq!(table.landscape_of(0), None);
        assert_eq!(table.landscape_of(4), None);
        assert_eq!(table.landscape_of(63), None);
        assert!(!table.is_empty());
        assert!(TerrainSlots::default().is_empty());
    }
}
