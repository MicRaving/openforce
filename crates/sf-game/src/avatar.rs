// SPDX-License-Identifier: GPL-3.0-or-later
//! The avatar of a new campaign (FIG-STAT-T3).
//!
//! A new game starts from the choices of the character-creation screen: a name, a sex, a head, a
//! school of magic or arms (the *archetype*), one specialisation of that school, and where the
//! pool of free stat points goes. The engine turns them into
//!
//! * the hero's sheet: level 1, the seven base attributes, two ability slots (the school and the
//!   specialisation at level 1), and
//! * a starter kit, `figure_template/starterkit/sk_<school><specialisation>.des`, whose
//!   `[Equipment] [Hero0]` rows are the first items the hero wears.
//!
//! [`UnitCatalog::build_avatar`] makes the figure from that: the base words as the sheet has them,
//! the kit worn like any unit's equipment (FIG-STAT-07), Life and Mana derived as for a hero
//! (FIG-STAT-04). The T-001 hero (a black mage, Cha and Wis raised to the level-1 cap) comes out
//! with the engine's own record.

use sf_assets::DesDocument;

use crate::figure::{Cell, Figure};
use crate::stats::{AttributeId, Stats};
use crate::units::UnitCatalog;

/// The base every attribute starts at, and the floor the screen lets it fall back to: the
/// screen's reset routine (0x00A07AE0) writes 25 (`0x19`) into both the "base" and the
/// "current" byte of all seven (FIG-STAT-T3, rule 2).
pub const BASE_STAT: u16 = 25;
/// Free stat points a new hero distributes: the same routine writes 30 (`0x1E`) into the
/// points-left byte (menu +0x600). Matches the save rule `stats + free = 5 * (level - 1) + 205`
/// of SAVE-01-17 (205 = 7 * 25 + 30).
pub const STAT_POOL: u16 = 30;
/// The level a new hero has.
pub const START_LEVEL: u8 = 1;
/// The hero's player number.
pub const HERO_OWNER: u16 = 1;
/// How many heads the head table offers (chunk 2049, ids `1..=32`).
pub const HEAD_COUNT: u16 = 32;

/// The seven base attributes the creation screen distributes, in the hero block's byte order
/// (`FIG-STAT-06`: Agility, Charisma, Dexterity, Intelligence, Stamina, Strength, Wisdom).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Stat {
    Agility,
    Charisma,
    Dexterity,
    Intelligence,
    Stamina,
    Strength,
    Wisdom,
}

impl Stat {
    /// The order the creation screen lists the attributes in: its caption table (0x00C07C90)
    /// reads Strength, Stamina, Dexterity, Agility, Intelligence, Wisdom, Charisma.
    pub const SCREEN: [Stat; 7] = [
        Stat::Strength,
        Stat::Stamina,
        Stat::Dexterity,
        Stat::Agility,
        Stat::Intelligence,
        Stat::Wisdom,
        Stat::Charisma,
    ];

    /// The attributes in the hero block's byte order.
    pub const ALL: [Stat; 7] = [
        Stat::Agility,
        Stat::Charisma,
        Stat::Dexterity,
        Stat::Intelligence,
        Stat::Stamina,
        Stat::Strength,
        Stat::Wisdom,
    ];

    fn index(self) -> usize {
        self as usize
    }

    /// The figure block this attribute sets.
    pub fn attribute(self) -> AttributeId {
        match self {
            Stat::Agility => AttributeId::Agility,
            Stat::Charisma => AttributeId::Charisma,
            Stat::Dexterity => AttributeId::Dexterity,
            Stat::Intelligence => AttributeId::Intelligence,
            Stat::Stamina => AttributeId::Stamina,
            Stat::Strength => AttributeId::Strength,
            Stat::Wisdom => AttributeId::Wisdom,
        }
    }

    /// The UI string id of the attribute's name (`0x112D..=0x1133`, `UI-01`).
    pub fn caption_id(self) -> u16 {
        match self {
            Stat::Wisdom => 0x112D,
            Stat::Intelligence => 0x112E,
            Stat::Strength => 0x112F,
            Stat::Agility => 0x1130,
            Stat::Dexterity => 0x1131,
            Stat::Stamina => 0x1132,
            Stat::Charisma => 0x1133,
        }
    }
}

/// A school the hero can start in. The number is the ability id of chunk 2039/2062 and the first
/// two digits of the starter kit's file name.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Archetype {
    LightFighter = 1,
    HeavyFighter = 2,
    RemoteFighter = 3,
    WhiteMage = 4,
    ElementalMage = 5,
    MindMage = 6,
    BlackMage = 7,
}

impl Archetype {
    /// In the order of the creation screen's buttons (`wizard, whitemagic, lightweapons, fighter,
    /// hybrid, mentalmagic, elementalmagic`, UI-01-21).
    pub const ALL: [Archetype; 7] = [
        Archetype::BlackMage,
        Archetype::WhiteMage,
        Archetype::LightFighter,
        Archetype::HeavyFighter,
        Archetype::RemoteFighter,
        Archetype::MindMage,
        Archetype::ElementalMage,
    ];

    pub fn school(self) -> u8 {
        self as u8
    }

    pub fn from_school(school: u8) -> Option<Archetype> {
        Archetype::ALL.into_iter().find(|a| a.school() == school)
    }

    /// How many specialisations the school has a starter kit for (the `sk_<school>NN` files).
    pub fn specs(self) -> u8 {
        match self {
            Archetype::LightFighter | Archetype::HeavyFighter => 4,
            Archetype::RemoteFighter => 2,
            Archetype::WhiteMage
            | Archetype::ElementalMage
            | Archetype::MindMage
            | Archetype::BlackMage => 3,
        }
    }

    /// The UI string id of the archetype's name (`0x1CBB..=0x1CC1`, in button order).
    pub fn caption_id(self) -> u16 {
        match self {
            Archetype::BlackMage => 0x1CBB,
            Archetype::WhiteMage => 0x1CBC,
            Archetype::LightFighter => 0x1CBD,
            Archetype::HeavyFighter => 0x1CBE,
            Archetype::RemoteFighter => 0x1CBF,
            Archetype::MindMage => 0x1CC0,
            Archetype::ElementalMage => 0x1CC1,
        }
    }

    /// The mesh stem of the archetype's button for `active` or not (UI-01-21).
    pub fn button_mesh(self, active: bool) -> &'static str {
        match (self, active) {
            (Archetype::BlackMage, false) => "ui_btn_pregame_avatar_wizard_default",
            (Archetype::BlackMage, true) => "ui_btn_pregame_avatar_wizard_active",
            (Archetype::WhiteMage, false) => "ui_btn_pregame_avatar_whitemagic_default",
            (Archetype::WhiteMage, true) => "ui_btn_pregame_avatar_whitemagic_active",
            (Archetype::LightFighter, false) => "ui_btn_pregame_avatar_lightweapons_default",
            (Archetype::LightFighter, true) => "ui_btn_pregame_avatar_lightweapons_active",
            (Archetype::HeavyFighter, false) => "ui_btn_pregame_avatar_fighter_default",
            (Archetype::HeavyFighter, true) => "ui_btn_pregame_avatar_fighter_active",
            (Archetype::RemoteFighter, false) => "ui_btn_pregame_avatar_hybrid_default",
            (Archetype::RemoteFighter, true) => "ui_btn_pregame_avatar_hybrid_active",
            (Archetype::MindMage, false) => "ui_btn_pregame_avatar_mentalmagic_default",
            (Archetype::MindMage, true) => "ui_btn_pregame_avatar_mentalmagic_active",
            (Archetype::ElementalMage, false) => "ui_btn_pregame_avatar_elementalmagic_default",
            (Archetype::ElementalMage, true) => "ui_btn_pregame_avatar_elementalmagic_active",
        }
    }

    /// The starter kit file for specialisation `spec` (`1..=specs`):
    /// `figure_template/starterkit/sk_0701.des`.
    pub fn kit_path(self, spec: u8) -> String {
        format!(
            "figure_template/starterkit/sk_{:02}{:02}.des",
            self.school(),
            spec
        )
    }
}

/// What the creation screen has chosen.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AvatarChoice {
    pub name: String,
    pub female: bool,
    /// A head id of chunk 2049 (`1..=`[`HEAD_COUNT`]).
    pub head: u16,
    pub archetype: Archetype,
    /// The specialisation, `1..=archetype.specs()`.
    pub spec: u8,
    /// The base attributes, indexed by [`Stat`].
    pub stats: [u16; 7],
    /// The hero's level: 1 for a new character, the saved level for an imported one.
    pub level: u8,
}

impl Default for AvatarChoice {
    /// The default hero: the one the T-001 trace played (a black mage whose Charisma and Wisdom
    /// take the pool). This is a *finished* choice, not the screen's opening state: the screen
    /// opens with [`AvatarChoice::engine_start`] (all 25, the pool unspent) and the player
    /// allocated these points.
    fn default() -> Self {
        let mut choice = AvatarChoice {
            name: "Hero".to_string(),
            female: false,
            head: 1,
            archetype: Archetype::BlackMage,
            spec: 1,
            stats: [BASE_STAT; 7],
            level: START_LEVEL,
        };
        for stat in [Stat::Charisma, Stat::Wisdom] {
            if let Some(value) = choice.stats.get_mut(stat.index()) {
                *value += STAT_POOL / 2;
            }
        }
        choice
    }
}

impl AvatarChoice {
    /// The state the creation screen opens in (reset routine 0x00A07AE0): the first school
    /// (ability id 1) and its first specialisation, every attribute at [`BASE_STAT`] and the
    /// whole [`STAT_POOL`] still to spend. The name, sex and head are not read from the engine
    /// (`draft`).
    pub fn engine_start() -> Self {
        AvatarChoice {
            name: "Hero".to_string(),
            female: false,
            head: 1,
            archetype: Archetype::LightFighter,
            spec: 1,
            stats: [BASE_STAT; 7],
            level: START_LEVEL,
        }
    }

    /// The hero a figure template describes (`figure_templates/FT_Tutorial.des`, UI-01-41): the
    /// `[Character]` block's name, sex, head, level and seven base attributes, and the school of
    /// its first `[Ability<n>]` block. [The template's `[Ability<n>]` levels and `[Plans]` are
    /// read by the shell's `play::TutorialHero`; the worn items come from
    /// [`StarterKit::from_des`] of the same file]
    pub fn from_template(doc: &DesDocument) -> Option<AvatarChoice> {
        let block = doc.root.child("Character")?;
        let number = |key: &str| block.record(key).and_then(|r| r.as_u32());
        let mut choice = AvatarChoice {
            name: block
                .record("Name")
                .and_then(|r| r.as_quoted())
                .unwrap_or("Hero")
                .to_string(),
            female: number("Female").is_some_and(|f| f != 0),
            head: number("Head")
                .and_then(|h| u16::try_from(h).ok())
                .filter(|h| (1..=HEAD_COUNT).contains(h))
                .unwrap_or(1),
            level: number("Level")
                .and_then(|l| u8::try_from(l).ok())
                .unwrap_or(START_LEVEL)
                .max(1),
            ..AvatarChoice::engine_start()
        };
        for (stat, key) in [
            (Stat::Strength, "Str"),
            (Stat::Stamina, "Sta"),
            (Stat::Dexterity, "Dex"),
            (Stat::Agility, "Agi"),
            (Stat::Wisdom, "Wis"),
            (Stat::Intelligence, "Int"),
            (Stat::Charisma, "Cha"),
        ] {
            if let (Some(value), Some(slot)) = (
                number(key).and_then(|v| u16::try_from(v).ok()),
                choice.stats.get_mut(stat.index()),
            ) {
                *slot = value;
            }
        }
        let school = block.children().find_map(|b| {
            b.name
                .strip_prefix("Ability")
                .and_then(|n| n.parse::<u8>().ok())
        });
        if let Some(archetype) = school.and_then(Archetype::from_school) {
            choice.set_archetype(archetype);
        }
        Some(choice)
    }

    /// How the screen shows an attribute: the base, and `+n` for the points put on it.
    pub fn stat_text(&self, stat: Stat) -> String {
        let spent = self.stat(stat).saturating_sub(BASE_STAT);
        if spent > 0 {
            format!("{BASE_STAT}+{spent}")
        } else {
            BASE_STAT.to_string()
        }
    }

    pub fn stat(&self, stat: Stat) -> u16 {
        self.stats.get(stat.index()).copied().unwrap_or(BASE_STAT)
    }

    /// Free points not yet put on an attribute.
    pub fn points_left(&self) -> u16 {
        let spent: u16 = self.stats.iter().map(|s| s.saturating_sub(BASE_STAT)).sum();
        STAT_POOL.saturating_sub(spent)
    }

    /// Move one point onto (`up`) or off an attribute (the screen's arrow handlers 0x00A06D50 and
    /// 0x00A06CB0 with the setter 0x00A07C40). An attribute stays between the base and `cap`
    /// (the level-1 `BaseStatMax`, which the screen's constructor looks up once with level 1 and
    /// keeps at menu +0x520), and points only come from the pool. Returns whether anything
    /// changed.
    pub fn adjust(&mut self, stat: Stat, up: bool, cap: u16) -> bool {
        let left = self.points_left();
        let Some(value) = self.stats.get_mut(stat.index()) else {
            return false;
        };
        if up && *value < cap && left > 0 {
            *value += 1;
            true
        } else if !up && *value > BASE_STAT {
            *value -= 1;
            true
        } else {
            false
        }
    }

    /// Put every point back into the pool.
    pub fn reset_stats(&mut self) {
        self.stats = [BASE_STAT; 7];
    }

    /// Choose a school; the specialisation falls back to the first.
    pub fn set_archetype(&mut self, archetype: Archetype) {
        self.archetype = archetype;
        self.spec = 1;
    }

    /// Step the specialisation through the school's kits, wrapping.
    pub fn cycle_spec(&mut self) {
        let specs = self.archetype.specs().max(1);
        self.spec = if self.spec >= specs { 1 } else { self.spec + 1 };
    }

    /// Step the head through the head table, wrapping.
    pub fn cycle_head(&mut self, forward: bool) {
        self.head = if forward {
            if self.head >= HEAD_COUNT {
                1
            } else {
                self.head + 1
            }
        } else if self.head <= 1 {
            HEAD_COUNT
        } else {
            self.head - 1
        };
    }

    /// The hero block's ability slots (SAVE-01-17): `[school, 0, 1]` for the school at level 1,
    /// `[school, spec, 1]` for the specialisation, the rest empty (`0xFF`).
    pub fn ability_slots(&self) -> [[u8; 3]; 10] {
        let mut slots = [[0xFF; 3]; 10];
        let school = self.archetype.school();
        if let Some(first) = slots.get_mut(0) {
            *first = [school, 0, 1];
        }
        if let Some(second) = slots.get_mut(1) {
            *second = [school, self.spec, 1];
        }
        slots
    }

    /// The 14 base-stat words in the hero block's order: the seven attributes, the four
    /// resistances (30), the three speeds (100) -- the creature-row order of FIG-STAT-06.
    pub fn base_words(&self) -> [u16; 14] {
        let mut words = [0u16; 14];
        for (slot, stat) in Stat::ALL.into_iter().enumerate() {
            if let Some(w) = words.get_mut(slot) {
                *w = self.stat(stat);
            }
        }
        for slot in 7..11 {
            if let Some(w) = words.get_mut(slot) {
                *w = RESISTANCE_BASE;
            }
        }
        for slot in 11..14 {
            if let Some(w) = words.get_mut(slot) {
                *w = SPEED_BASE;
            }
        }
        words
    }
}

/// The base of each resistance of a new hero (every char save and the T-001 hero: 30).
pub const RESISTANCE_BASE: u16 = 30;
/// The base of walk, fight and cast speed of a new hero (100: normal speed).
pub const SPEED_BASE: u16 = 100;

/// The items a starter kit puts on the hero: `(slot, item id)` from its `[Equipment] [Hero0]`
/// block, and its spells (`[Spells]`, SPELL-01-03): the scrolls of the spell book and the spells
/// the hero has memorised, both as item ids (GameData chunk 2018 names the spell of each).
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct StarterKit {
    pub equipment: Vec<(u8, u16)>,
    /// `[Spells] [Spellbook]`: scroll items.
    pub spellbook: Vec<u16>,
    /// `[Spells] [Memorized] [Hero0]`: the hero's spell-bar items, at most 10.
    pub memorized: Vec<u16>,
    /// `[Creo] [Runeboard]`: the item of each `Hero1..5` (`Creo = item`) and `WorkerRace0..5`
    /// block, the rune board a new game starts with (the profile reader 0x0059F930: `HeroN` to
    /// page `0x11` slot `N - 1`, `WorkerRaceN` to page `0x12 + N`; HERO-01-02).
    pub runeboard: Vec<(crate::heroes::BoardSlot, u16)>,
}

impl StarterKit {
    /// Read a kit file (`DataN = slot, item`).
    pub fn from_des(doc: &DesDocument) -> StarterKit {
        let mut equipment = Vec::new();
        let hero = doc.root.child("Equipment").and_then(|e| e.child("Hero0"));
        if let Some(hero) = hero {
            for record in hero.all_records() {
                let Some(list) = record.as_u32_list() else {
                    continue;
                };
                if let [slot, item] = list.as_slice() {
                    if let (Ok(slot), Ok(item)) = (u8::try_from(*slot), u16::try_from(*item)) {
                        equipment.push((slot, item));
                    }
                }
            }
        }
        let items = |node: Option<&sf_assets::DesBlock>| -> Vec<u16> {
            node.map(|n| {
                n.all_records()
                    .filter_map(|r| r.as_u32_list())
                    .filter_map(|list| list.first().and_then(|v| u16::try_from(*v).ok()))
                    .collect()
            })
            .unwrap_or_default()
        };
        let spells = doc.root.child("Spells");
        let spellbook = items(spells.and_then(|s| s.child("Spellbook")));
        let memorized = items(
            spells
                .and_then(|s| s.child("Memorized"))
                .and_then(|m| m.child("Hero0")),
        );
        let mut runeboard = Vec::new();
        if let Some(board) = doc
            .root
            .child("Creo")
            .and_then(|c| c.child("Runeboard"))
            .or_else(|| doc.root.child("Runeboard"))
        {
            let item_of = |name: &str| {
                board
                    .child(name)
                    .and_then(|b| b.record("Creo"))
                    .and_then(|r| r.as_u32())
                    .and_then(|v| u16::try_from(v).ok())
                    .filter(|v| *v != 0)
            };
            for n in 1..=crate::heroes::HERO_SLOTS as u8 {
                if let Some(item) = item_of(&format!("Hero{n}")) {
                    runeboard.push((crate::heroes::BoardSlot::Hero(n - 1), item));
                }
            }
            for n in 0..crate::heroes::WORKER_SLOTS as u8 {
                if let Some(item) = item_of(&format!("WorkerRace{n}")) {
                    runeboard.push((crate::heroes::BoardSlot::Worker(n), item));
                }
            }
        }
        StarterKit {
            equipment,
            spellbook,
            memorized,
            runeboard,
        }
    }

    /// The spells of the hero's spell bar: the memorised items' spells (chunk 2018), in order.
    pub fn bar_spells(&self, catalog: &crate::spells::SpellCatalog) -> Vec<u16> {
        self.memorized
            .iter()
            .filter_map(|item| catalog.spell_of_item(*item))
            .collect()
    }
}

impl UnitCatalog {
    /// The highest a base attribute of a level-1 hero may be raised to (`BaseStatMax`).
    pub fn start_stat_cap(&self) -> u16 {
        u16::from(self.level_row(START_LEVEL).stat_max)
    }

    /// The figure of a new campaign's avatar (FIG-STAT-T3): level 1, the sheet's base words, the
    /// kit worn, Life and Mana derived as for a hero, the weapon blocks from the worn weapons (not scaled by the level's factor).
    /// Unit id 0 (the avatar is not a unit-table row), owner [`HERO_OWNER`], race 0.
    pub fn build_avatar(&self, choice: &AvatarChoice, kit: &StarterKit, cell: Cell) -> Figure {
        let mut stats = Stats::default();
        let words = choice.base_words();
        let blocks = [
            AttributeId::Agility,
            AttributeId::Charisma,
            AttributeId::Dexterity,
            AttributeId::Intelligence,
            AttributeId::Stamina,
            AttributeId::Strength,
            AttributeId::Wisdom,
            AttributeId::ResistFire,
            AttributeId::ResistIce,
            AttributeId::ResistBlack,
            AttributeId::ResistMind,
            AttributeId::WalkSpeed,
            AttributeId::FightSpeed,
            AttributeId::CastSpeed,
        ];
        for (id, word) in blocks.into_iter().zip(words) {
            stats.get_mut(id).base = word;
        }
        let mut figure = Figure {
            cell,
            destination: cell,
            level: choice.level.max(1),
            owner: HERO_OWNER,
            unit_id: 0,
            // The creation choice's head goes to the figure record's head word (record +180,
            // setter 0x006B6B30; the avatar's creation routine 0x006BA390, FIG-STAT-477).
            head: choice.head,
            // The engine gives the avatar job kind 10 at creation and keeps it across job
            // switches (FIG-STAT.md:476; the read 0x00679DA0 tests the current job record's kind
            // byte at +2 via 0x006C4DD0). Every rule that branches on the avatar reads it - the
            // step check's hard blocker (PATH-01-T5), the battle scan (0x0075E491), the HUD. A
            // fresh avatar used to leave it 0; a loaded one got it from the record
            // (`figrecord::apply_modelled`), so only the freshly created avatar was unmarked.
            job: crate::job::JobRecord {
                task: crate::figure::KIND_AVATAR,
                ..Default::default()
            },
            // The trace's avatar record carries scale 100 at +515 (FIG-STAT-T5); the draw reads
            // 1.0 for a figure id below 0x100 whatever the word (0x007DA4B0).
            scale: 100,
            // The creation screen's sex is the figure's creation flag (0x800, FIG-STAT-07): a
            // unit's comes from the creature row, the avatar's from the player, and the figure
            // record is where a save keeps it.
            flags: if choice.female {
                crate::figure::figure_flags::FEMALE
            } else {
                0
            },
            stats,
            ..Figure::default()
        };
        for &(slot, item) in &kit.equipment {
            self.wear(&mut figure, slot, item);
        }
        self.refresh_set_bonus(&mut figure);
        self.derive_life_mana(&mut figure, true);
        self.arm(&mut figure, false);
        // A bare avatar fights with its hands (0x006FF9F5, as the rune heroes do): without a
        // worn weapon its blow would roll 0..0 and never hurt (NPCSPELL-r43, COMBAT-01-04).
        if figure.melee == crate::figure::Weapon::default() {
            figure.melee = crate::heroes::BARE_HANDS;
        }
        figure
    }
}

/// The map object type of the start monument: the statues-and-pillars circle a campaign's first
/// map opens on (chunk 2050; only `000_Greyfell` and `P101_Mirraw_Thur` carry one).
pub const START_MONUMENT_TYPE: u16 = 2435;

/// Cells in front of the start monument's centre where the avatar materialises.
const START_MONUMENT_OFFSET_Y: i32 = -2;

/// Where a new campaign puts the avatar (SCRIPT-01-14): two cells in front of the map's start
/// monument (the `0x1D` object of type [`START_MONUMENT_TYPE`]), else the map's first start
/// point (chunk `0x37`, the bindstone). `None` when the map has neither, or the cell is outside
/// the grid. [exact for 000_Greyfell: T-001 puts the avatar at (69,265) on tick 2, the monument
/// centre is (69,267); draft for the offset on other maps]
pub fn campaign_start_cell(doc: &sf_map::MapDocument, side: u16) -> Option<Cell> {
    let monument = doc
        .views
        .world_objects
        .iter()
        .find(|o| o.object_type == START_MONUMENT_TYPE)
        .and_then(|o| {
            let y = i32::from(o.id_high) + START_MONUMENT_OFFSET_Y;
            Some(Cell::new(o.id_low, u16::try_from(y).ok()?))
        });
    monument
        .or_else(|| {
            doc.views
                .start_points
                .first()
                .map(|p| Cell::new(p.w0, p.w1))
        })
        .filter(|c| c.x < side && c.y < side)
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
    fn a_figure_template_gives_the_tutorial_hero() {
        let doc = DesDocument::parse(
            b"[Character]\n{\n\tLevel = 5\n\tName = \"Tahira\"\n\tFemale = 1\n\tHead = 3\n\tStr = 25\n\tSta = 34\n\tDex = 34\n\tAgi = 25\n\tWis = 41\n\tInt = 38\n\tCha = 28\n\t[Ability4]\n\t{\n\t\tLevel = 2\n\t}\n}\n",
        )
        .unwrap();
        let c = AvatarChoice::from_template(&doc).unwrap();
        assert_eq!(
            (c.name.as_str(), c.female, c.head, c.level),
            ("Tahira", true, 3, 5)
        );
        assert_eq!(c.stat(Stat::Wisdom), 41);
        assert_eq!(c.stat(Stat::Stamina), 34);
        assert_eq!(c.archetype, Archetype::WhiteMage);
    }

    #[test]
    fn the_default_hero_spends_the_whole_pool_on_charisma_and_wisdom() {
        let c = AvatarChoice::default();
        assert_eq!(c.points_left(), 0);
        assert_eq!(
            c.base_words(),
            [25, 40, 25, 25, 25, 25, 40, 30, 30, 30, 30, 100, 100, 100]
        );
        assert_eq!(c.ability_slots()[0], [7, 0, 1]);
        assert_eq!(c.ability_slots()[1], [7, 1, 1]);
        assert_eq!(c.ability_slots()[2], [0xFF; 3]);
    }

    #[test]
    fn points_move_between_the_pool_and_the_attributes_within_the_cap() {
        let mut c = AvatarChoice::default();
        assert!(!c.adjust(Stat::Strength, true, 40), "the pool is empty");
        assert!(c.adjust(Stat::Wisdom, false, 40));
        assert_eq!(c.points_left(), 1);
        assert!(c.adjust(Stat::Strength, true, 40));
        assert!(
            !c.adjust(Stat::Charisma, true, 40),
            "the pool is empty again"
        );
        assert!(!c.adjust(Stat::Agility, false, 40), "never below the base");
        for _ in 0..30 {
            c.adjust(Stat::Charisma, false, 40);
        }
        for _ in 0..30 {
            c.adjust(Stat::Strength, true, 40);
        }
        assert_eq!(c.stat(Stat::Strength), 40, "the level-1 cap holds");
        c.reset_stats();
        assert_eq!(c.points_left(), STAT_POOL);
    }

    #[test]
    fn the_screen_opens_with_the_engines_start_state() {
        let c = AvatarChoice::engine_start();
        assert_eq!(c.points_left(), STAT_POOL);
        assert_eq!(c.stats, [BASE_STAT; 7]);
        assert_eq!((c.archetype.school(), c.spec), (1, 1));
        assert_eq!(c.stat_text(Stat::Strength), "25");
        let mut c = c;
        for _ in 0..20 {
            c.adjust(Stat::Strength, true, 40);
        }
        assert_eq!(c.stat(Stat::Strength), 40, "capped at the level-1 maximum");
        assert_eq!(c.stat_text(Stat::Strength), "25+15");
        assert_eq!(c.points_left(), 15);
        assert_eq!(
            Stat::SCREEN.map(Stat::caption_id),
            [0x112F, 0x1132, 0x1131, 0x1130, 0x112E, 0x112D, 0x1133]
        );
    }

    #[test]
    fn archetypes_map_to_schools_kits_and_back() {
        for a in Archetype::ALL {
            assert_eq!(Archetype::from_school(a.school()), Some(a));
            assert!(a.specs() >= 2);
        }
        assert_eq!(
            Archetype::BlackMage.kit_path(1),
            "figure_template/starterkit/sk_0701.des"
        );
        let mut c = AvatarChoice::default();
        c.set_archetype(Archetype::RemoteFighter);
        c.cycle_spec();
        c.cycle_spec();
        assert_eq!(c.spec, 1);
    }

    #[test]
    fn a_kit_file_lists_the_heros_items() {
        let doc = DesDocument::parse(
            b"[Equipment]\n{\n\t[Hero0]\n\t{\n\t\tData0 = 1, 684  // dagger\n\t\tData1 = 2, 578\n\t}\n}\n",
        )
        .unwrap();
        assert_eq!(
            StarterKit::from_des(&doc).equipment,
            vec![(1, 684), (2, 578)]
        );
    }

    #[test]
    fn a_kit_file_lists_the_heros_spells() {
        let doc = DesDocument::parse(
            b"[Spells]\n{\n\t[Spellbook]\n\t{\n\t\tData0 = 1585   // Scroll Pain\n\t}\n\t[Memorized]\n\t{\n\t\t[Hero0]\n\t\t{\n\t\t\tData0 = 1578   // Spell\n\t\t}\n\t}\n}\n",
        )
        .unwrap();
        let kit = StarterKit::from_des(&doc);
        assert_eq!(kit.spellbook, vec![1585]);
        assert_eq!(kit.memorized, vec![1578]);
    }
}
