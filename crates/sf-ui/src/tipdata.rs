// SPDX-License-Identifier: GPL-3.0-or-later
//! Where each tooltip of the game comes from: the keys of the extended tooltip table (chunk 2059)
//! per control, and the two tables that map a unit and a building to its description
//! (`UI-01-44`).
//!
//! The ids of the controls are the ones the UI init routines hand to `SetExtTooltip`
//! (`CUiBottom` `0x009CC110`, `CUiCInventory` `0x009B4870` with its page classes
//! `0x009B..` / `0x009C..`, the stat page `0x009BEBB0`); the texts of the table say which control
//! each belongs to. The unit and building tables are read from the executable's data
//! (`0x00BFCCD4`, 48 rows, and `0x00BFCE54`, 118 rows; each row is a key, a pad word, the
//! tooltip id, a pad word; the keys are the unit id of chunk 2024 and the building id of
//! chunk 2029).

/// The extended tooltips of the HUD (chunk 2059 keys).
pub mod hud {
    pub const MINIMAP: u16 = 1;
    pub const ARMOUR: u16 = 0x69;
    pub const LIFE: u16 = 0x6a;
    pub const MANA: u16 = 0x6b;
    /// The level and experience bar.
    pub const XP: u16 = 0x86;
    /// Resource reserves: wood, stone, iron, moonsilver, aria, lenya, food (the HUD's slot
    /// order; the table lists wood, iron, stone, ...).
    pub const RESOURCES: [u16; 7] = [0x8d, 0x8f, 0x8e, 0x90, 0x91, 0x92, 0x93];
    pub const CLOCK: u16 = 0x94;
    /// The Menu button (0x009DF550; the older text 0x95 is set by no code).
    pub const OPTIONS: u16 = 0x174;
    /// An effect icon on the portrait, helpful and harmful (0x00A43510).
    pub const STATUS: [u16; 2] = [0xaa, 0xab];
    /// The symbol of the avatar in the quick-select row.
    pub const AVATAR: u16 = 0x96;
    /// A hero's symbol and a worker race's in the same row, and the button of a control group
    /// (0x009E5730).
    pub const HERO: u16 = 0x97;
    pub const WORKERS: u16 = 0x9e;
    pub const GROUP: u16 = 0x9d;
    /// The cells of the multi-selection panel (0x00A47170): one unit, a stack, and a cell the
    /// orders go to alone.
    pub const CELL_SINGLE: u16 = 0xa3;
    pub const CELL_STACK: u16 = 0xa4;
    pub const CELL_HIGHLIGHTED: u16 = 0xa6;

    /// The tooltip of a selection cell: a highlighted one says what the highlight does, any
    /// other how to highlight it.
    pub fn selection_cell(highlighted: bool, count: u16) -> u16 {
        if highlighted {
            CELL_HIGHLIGHTED
        } else if count > 1 {
            CELL_STACK
        } else {
            CELL_SINGLE
        }
    }
    /// The control-group tab: empty slot with a selection (define), the group that is the
    /// selection (ungroup), another occupied slot (reassign), and the disabled tab
    /// (`0x009E5AA0`, UI-01-75).
    pub const GROUP_DEFINE: u16 = 0x99;
    pub const GROUP_UNGROUP: u16 = 0x9a;
    pub const GROUP_REASSIGN: u16 = 0x9b;
    pub const GROUP_DISABLED: u16 = 0x9c;

    /// The tooltip key of a control-group tab in its current state; the same three tests that
    /// choose the tab's face (nothing selected, the slot occupied, the slot is the selection).
    pub fn group_tab(nothing_selected: bool, occupied: bool, is_selection: bool) -> u16 {
        if nothing_selected {
            GROUP_DISABLED
        } else if !occupied {
            GROUP_DEFINE
        } else if is_selection {
            GROUP_UNGROUP
        } else {
            GROUP_REASSIGN
        }
    }
    /// The portrait of the selected figure.
    pub const PORTRAIT: u16 = 0xa9;
    pub const FORMATION: u16 = 0xa2;
    pub const INVENTORY: u16 = 0xb6;
    pub const MONUMENT: u16 = 0x117;
    pub const FORMATIONS: [u16; 3] = [0xb8, 0xb9, 0xba];
}

/// The extended tooltips of the character window (chunk 2059 keys).
pub mod window {
    use crate::questbook::Page;

    /// The page toggles.
    pub fn toggle(page: Page) -> u16 {
        match page {
            Page::Equipment => 2,
            Page::Questbook => 3,
            Page::Spellbook => 4,
            Page::Runeboard => 5,
            Page::Plans => 6,
            Page::CharInfo => 7,
        }
    }

    pub const CLOSE: u16 = 0x16;
    pub const TRASH: u16 = 0xc;
    pub const QUEST_ACTIVE: u16 = 0x40;
    pub const QUEST_SOLVED: u16 = 0x41;

    /// The container's empty space, per page: equipment, scrolls, runes, plans, quest items.
    pub fn container(page: Page) -> Option<u16> {
        match page {
            Page::Equipment => Some(0xa),
            Page::Spellbook => Some(0x1f),
            Page::Runeboard => Some(0x22),
            Page::Plans => Some(0x30),
            Page::Questbook => Some(0x3f),
            Page::CharInfo => None,
        }
    }

    /// The container's pager, per page.
    pub fn container_pager(page: Page) -> Option<u16> {
        match page {
            Page::Equipment => Some(0xb),
            Page::Spellbook => Some(0x20),
            Page::Plans => Some(0x3c),
            Page::Questbook => Some(0x44),
            Page::Runeboard | Page::CharInfo => None,
        }
    }

    /// The description of a page's items: wearable, scroll, rune, plan, quest item.
    pub fn item(page: Page) -> Option<u16> {
        match page {
            Page::Equipment => Some(8),
            Page::Spellbook => Some(0x1e),
            Page::Runeboard => Some(0x21),
            Page::Plans => Some(0x2f),
            Page::Questbook => Some(0x3e),
            Page::CharInfo => None,
        }
    }

    pub const UNUSABLE_ITEM: u16 = 9;
    /// A rune the avatar does not meet the requirements of (0x009BEE50, page 2).
    pub const RUNE_UNUSABLE: u16 = 0x2d;
    /// An occupied hero place and an occupied worker place of the rune board; the hero place when
    /// its hero is summoned (0x009C2C60) and the worker place when activated (0x009C3410).
    pub const RUNE_HERO_PLACED: u16 = 0x23;
    pub const RUNE_HERO_ACTIVE: u16 = 0x2e;
    pub const RUNE_WORKER_PLACED: u16 = 0x24;
    pub const RUNE_WORKER_ACTIVE: u16 = 0x2c;
    /// An empty hero place the avatar's level has not opened yet (0x009C2C60).
    pub const RUNE_SHAFT_LOCKED: u16 = 0x161;
    /// The seven equipment slots by slot number (the order of `FDefStaticTooltip`).
    pub const DOLL_SLOTS: [u16; 7] = [0xd, 0xe, 0xf, 0x10, 0x13, 0x12, 0x11];
    pub const BOOK_PAGER: u16 = 0x1d;
    pub const PLAN_PAGER: u16 = 0x32;
    pub const MEMORY_USED: u16 = 0x17;
    pub const MEMORY_FREE: u16 = 0x18;
    /// A memory slot a hero does not have: the blocker `<Ctrl>imgHeroBlocked`
    /// (`ui_cnt_spellbook_t2_slotblocker.msb`, 0x009BA7C0, shown by 0x009B2EC0; text 0x009C1080).
    pub const MEMORY_DISABLED: u16 = 0x19;
    /// A spell of the book the shown character may memorise, and one it may not (0x009C2A10).
    pub const BOOK_SPELL: u16 = 0x1b;
    pub const BOOK_SPELL_UNUSABLE: u16 = 0x1a;
    /// The hand a two-handed weapon closes and the legs a robe covers (0x009BD9B0).
    pub const HAND_CLOSED: u16 = 0x17b;
    pub const LEGS_COVERED: u16 = 0x17a;
    /// A free slot of the building board and of the unit board; a building plan and a unit plan.
    pub const BUILDING_BOARD_EMPTY: u16 = 0x3a;
    pub const UNIT_BOARD_EMPTY: u16 = 0x3b;
    pub const BUILDING_PLAN: u16 = 0x31;
    pub const UNIT_PLAN: u16 = 0x33;
    /// An empty hero rune slot; the worker rune slots (human, dwarf, elf, orc, troll, dark elf).
    pub const RUNE_HERO_SLOT: u16 = 0x25;
    pub const RUNE_RACE_SLOTS: [u16; 6] = [0x26, 0x27, 0x28, 0x29, 0x2a, 0x2b];
    /// The head line of the sheet.
    pub const ARMOUR: u16 = 0x69;
    pub const LIFE: u16 = 0x6a;
    pub const MANA: u16 = 0x6b;
    pub const BOOK_EMPTY: u16 = 0x1c;
    /// The race stores of the plans page, in the window's race order.
    pub const PLAN_RACES: [u16; 6] = [0x34, 0x35, 0x36, 0x37, 0x38, 0x39];
    /// The character buttons: on the character info page, and on the equipment page
    /// (0x009C2B50).
    pub const SELECT_AVATAR: u16 = 0x8b;
    pub const SELECT_HERO: u16 = 0x8c;
    pub const INVENTORY_AVATAR: u16 = 0x14;
    pub const INVENTORY_HERO: u16 = 0x15;
    /// The headings of the sheet: stats, resistances, speed.
    pub const HEAD_STATS: u16 = 0x7a;
    pub const HEAD_RESIST: u16 = 0x7b;
    pub const HEAD_SPEED: u16 = 0x7c;
    pub const HEAD_ABILITIES: u16 = 0x7d;
    pub const COL_BASE: u16 = 0x7f;
    pub const COL_CURRENT: u16 = 0x80;
    pub const ABILITY_POINTS: u16 = 0x83;
    pub const STAT_POINTS: u16 = 0x84;
    pub const LEVEL_BAR: u16 = 0x86;
    pub const ABILITY_ARROWS: u16 = 0x87;
    pub const STAT_ARROWS: u16 = 0x88;
    /// Strength, stamina, dexterity, agility, intelligence, wisdom, charisma.
    pub const STATS: [u16; 7] = [0x6c, 0x6d, 0x6e, 0x6f, 0x70, 0x71, 0x72];
    /// Fire, ice, black, mind.
    pub const RESISTS: [u16; 4] = [0x73, 0x74, 0x75, 0x76];
    /// Run, fight, cast (the table lists fight, cast, run).
    pub const SPEEDS: [u16; 3] = [0x79, 0x77, 0x78];

    /// The ability tooltip of a school (`spec` 0) or one of its specialisations, by the
    /// ability table's `(ability, specialisation)`. The tooltip table lists the schools Light,
    /// Heavy, Ranged, White, Black, Elemental, Mind and then the specialisations.
    pub fn ability(school: u8, spec: u8) -> Option<u16> {
        const SCHOOLS: [(u8, u16); 7] = [
            (1, 76),
            (2, 77),
            (3, 78),
            (4, 79),
            (7, 80),
            (5, 81),
            (6, 82),
        ];
        const SPECS: [((u8, u8), u16); 22] = [
            ((2, 1), 83),
            ((2, 2), 84),
            ((2, 4), 85),
            ((2, 3), 86),
            ((1, 2), 87),
            ((1, 3), 88),
            ((1, 1), 89),
            ((1, 4), 90),
            ((3, 1), 91),
            ((3, 2), 92),
            ((4, 1), 93),
            ((4, 2), 94),
            ((4, 3), 95),
            ((7, 1), 96),
            ((7, 2), 97),
            ((7, 3), 98),
            ((5, 1), 99),
            ((5, 2), 100),
            ((5, 3), 101),
            ((6, 1), 102),
            ((6, 2), 103),
            ((6, 3), 104),
        ];
        if spec == 0 {
            SCHOOLS.iter().find(|(s, _)| *s == school).map(|(_, e)| *e)
        } else {
            SPECS
                .iter()
                .find(|(k, _)| *k == (school, spec))
                .map(|(_, e)| *e)
        }
    }
}

/// The extended tooltips of the RTS commands.
pub mod rts {
    /// The claim of a free monument, and the same place with enemies by the stone (0x00A4E420).
    pub const CLAIM: u16 = 0x172;
    pub const CLAIM_ENEMIES: u16 = 0x180;
    /// The Abandon button (0x00A4AEE0).
    pub const RELEASE: u16 = 0x173;
    /// The bindstone's two buttons, both out of the avatar's reach, and its detail view.
    pub const BIND: u16 = 0x17d;
    pub const TRAVEL: u16 = 0x17c;
    pub const BIND_TOO_FAR: u16 = 0x114;
    pub const BINDSTONE: u16 = 0x116;
    /// The monument window: the production in progress, a waiting one, the progress bar, the
    /// workers and the units against their caps, the rune power.
    pub const QUEUE_HEAD: u16 = 0x9f;
    pub const QUEUE: u16 = 0xa0;
    pub const QUEUE_BAR: u16 = 0xa1;
    pub const WORKERS: u16 = 0x170;
    pub const UNITS: u16 = 0x171;
    pub const RUNE_POWER: u16 = 0x164;
    /// The army-level button: "%i units ... %i food" (0x00A46AC0).
    pub const ARMY_LEVEL: u16 = 0x119;
}

/// The extended tooltips of the merchant window (0x00C01D4E, 0x00C01D6C).
pub mod trade {
    /// The merchant's goods by tab: equipment, spells, runes, plans, quest items and valuables.
    pub const GOODS: [u16; 5] = [0x16b, 0x16c, 0x16d, 0x16e, 0x16f];
    pub const GOODS_PAGER: u16 = 0x166;
    pub const OWN_PAGER: u16 = 0x167;
    /// The purse's gold, silver and copper: a short hint each over one text.
    pub const COINS: [u16; 3] = [0x1afd, 0x1afe, 0x1aff];
    pub const PURSE: u16 = 0x168;
}

/// The description of a unit (chunk 2024 id), from the executable's table.
pub fn unit_ext(unit: u16) -> Option<u16> {
    UNIT_EXT.iter().find(|(k, _)| *k == unit).map(|(_, v)| *v)
}

/// The description of a building (chunk 2029 id), from the executable's table.
pub fn building_ext(building: u16) -> Option<u16> {
    BUILDING_EXT
        .iter()
        .find(|(k, _)| *k == building)
        .map(|(_, v)| *v)
}

/// Unit id -> tooltip id (`0x00BFCCD4`).
pub const UNIT_EXT: [(u16, u16); 48] = [
    (543, 282),
    (544, 283),
    (538, 284),
    (539, 285),
    (537, 286),
    (540, 287),
    (542, 288),
    (541, 289),
    (574, 412),
    (576, 413),
    (575, 414),
    (569, 415),
    (570, 416),
    (571, 417),
    (573, 418),
    (572, 419),
    (550, 385),
    (552, 387),
    (545, 388),
    (547, 386),
    (548, 389),
    (549, 390),
    (551, 391),
    (546, 392),
    (553, 437),
    (554, 438),
    (560, 441),
    (556, 436),
    (557, 434),
    (558, 435),
    (559, 440),
    (555, 439),
    (577, 464),
    (578, 467),
    (579, 466),
    (580, 463),
    (581, 465),
    (582, 460),
    (583, 461),
    (584, 462),
    (561, 483),
    (562, 486),
    (563, 482),
    (564, 485),
    (565, 488),
    (566, 484),
    (567, 481),
    (568, 487),
];

/// Building id -> tooltip id (`0x00BFCE54`).
pub const BUILDING_EXT: [(u16, u16); 118] = [
    (18, 290),
    (16, 291),
    (10, 292),
    (11, 293),
    (12, 302),
    (3, 295),
    (4, 296),
    (9, 297),
    (2, 298),
    (14, 299),
    (1, 300),
    (8, 301),
    (6, 294),
    (19, 303),
    (136, 304),
    (15, 305),
    (13, 306),
    (75, 307),
    (7, 308),
    (5, 309),
    (17, 310),
    (32, 311),
    (203, 553),
    (200, 547),
    (45, 432),
    (43, 422),
    (41, 420),
    (49, 427),
    (42, 421),
    (135, 431),
    (51, 428),
    (47, 426),
    (134, 433),
    (52, 429),
    (53, 430),
    (48, 425),
    (44, 423),
    (46, 424),
    (205, 557),
    (198, 551),
    (33, 402),
    (38, 407),
    (30, 410),
    (36, 406),
    (39, 408),
    (23, 398),
    (22, 395),
    (28, 396),
    (29, 400),
    (31, 401),
    (20, 393),
    (27, 404),
    (21, 394),
    (26, 403),
    (25, 411),
    (40, 409),
    (55, 399),
    (34, 405),
    (24, 397),
    (204, 554),
    (199, 548),
    (72, 458),
    (138, 459),
    (71, 456),
    (65, 447),
    (60, 444),
    (61, 445),
    (64, 446),
    (137, 454),
    (58, 442),
    (67, 450),
    (59, 443),
    (63, 449),
    (57, 457),
    (70, 455),
    (62, 451),
    (68, 453),
    (69, 452),
    (66, 448),
    (206, 558),
    (201, 552),
    (139, 479),
    (84, 477),
    (76, 470),
    (77, 471),
    (80, 473),
    (83, 476),
    (73, 468),
    (82, 474),
    (74, 469),
    (79, 475),
    (78, 472),
    (140, 480),
    (81, 478),
    (207, 555),
    (202, 549),
    (98, 506),
    (103, 504),
    (87, 491),
    (102, 503),
    (85, 489),
    (95, 497),
    (86, 490),
    (89, 498),
    (56, 507),
    (91, 496),
    (99, 500),
    (100, 502),
    (92, 494),
    (133, 508),
    (94, 499),
    (96, 501),
    (104, 505),
    (88, 492),
    (90, 493),
    (93, 495),
    (208, 556),
    (197, 550),
];

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_tables_have_the_engines_row_counts_and_distinct_keys() {
        assert_eq!(UNIT_EXT.len(), 48);
        assert_eq!(BUILDING_EXT.len(), 118);
        let mut keys: Vec<u16> = BUILDING_EXT.iter().map(|(k, _)| *k).collect();
        keys.sort_unstable();
        keys.dedup();
        assert_eq!(keys.len(), 118);
        assert_eq!(unit_ext(543), Some(282));
        assert_eq!(building_ext(18), Some(290));
    }

    #[test]
    fn abilities_map_to_their_description() {
        assert_eq!(window::ability(1, 0), Some(76));
        assert_eq!(window::ability(7, 0), Some(80));
        assert_eq!(window::ability(5, 3), Some(101));
        assert_eq!(window::ability(9, 0), None);
    }
}

#[cfg(test)]
mod group_tab_tests {
    use super::hud::{group_tab, GROUP_DEFINE, GROUP_DISABLED, GROUP_REASSIGN, GROUP_UNGROUP};

    #[test]
    fn tab_tooltip_follows_the_face() {
        assert_eq!(group_tab(true, true, true), GROUP_DISABLED);
        assert_eq!(group_tab(false, false, false), GROUP_DEFINE);
        assert_eq!(group_tab(false, true, true), GROUP_UNGROUP);
        assert_eq!(group_tab(false, true, false), GROUP_REASSIGN);
    }
}
