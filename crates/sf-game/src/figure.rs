// SPDX-License-Identifier: GPL-3.0-or-later
//! A figure: position, attributes, path state and its three job records.
//!
//! [`Figure::from_engine_record`] reads the original engine's 691-byte in-memory figure record
//! (docs/spec/CORE-00-anchors.md ANC-05, FIG-JOB, PATH-01) so a world can be seeded from a trace
//! or a save and compared with it field by field.

use crate::corpse::CorpsePose;
use crate::direction::{Direction, PathCode};
use crate::job::{JobId, JobRecord, JobTarget};
use crate::stats::{Attribute, AttributeId, Stats};
use std::collections::VecDeque;

/// Size of one figure record in the engine's figure table.
pub const ENGINE_RECORD_SIZE: usize = 0x2B3;

/// A grid cell (moved to `sf-view`, re-exported here).
pub use sf_view::Cell;

/// Figure flag bits (record +20).
pub mod figure_flags {
    pub const UNDEAD: u32 = 0x0000_0001;
    pub const RESERVED_ONLY: u32 = 0x0000_0002;
    pub const AGGROED: u32 = 0x0000_0004;
    pub const DEAD: u32 = 0x0000_0008;
    pub const REDO: u32 = 0x0000_0010;
    /// The walker's last step was refused and it waits (0x007693A0).
    pub const WALK_JOB_WAIT: u32 = 0x0000_0080;
    pub const FREEZED: u32 = 0x0000_0100;
    pub const HAS_LOOT: u32 = 0x0000_0200;
    pub const HAS_DIALOG: u32 = 0x0000_0400;
    /// The creature row's `Flags` bit 0 (record +20; SFSF `FEMALE`).
    pub const FEMALE: u32 = 0x0000_0800;
    pub const GOT_AGGRO: u32 = 0x0000_1000;
    /// Set on a monster that is falling back; the battle check leaves it alone.
    pub const RETREATING: u32 = 0x0000_2000;
    pub const NO_WAY_TO_TARGET: u32 = 0x0000_4000;
    /// SFSF `UNKILLABLE` (0x01000000; the creature row's `Flags` bit 1): the damage path restores
    /// the figure instead of letting it die (COMBAT-01-06 step 8).
    pub const UNKILLABLE: u32 = 0x0100_0000;
    /// SFSF `TOWER` (bit 17): the shooter a completed tower carries on its top. It is part of
    /// the building — never a target (AI-01, COMBAT-01-07), never selectable, never ordered.
    pub const TOWER: u32 = 0x0002_0000;
    /// Two figures swapped cells on their last step (0x007693A0, SFSF `IS_SWAPPING`).
    pub const IS_SWAPPING: u32 = 0x0004_0000;
    /// SFSF `CUR_ACTIVE_DIALOG` (0x80000): a dialog is open on the figure; it is not pushed aside
    /// (0x006D3117). Traced: set at the dialog's begin, cleared at its return to idle (DIALOG-01-06,
    /// `0x800400 -> 0x880400 -> 0x800000`).
    pub const CUR_ACTIVE_DIALOG: u32 = 0x0008_0000;
    /// The old name of [`figure_flags::CUR_ACTIVE_DIALOG`].
    pub const IN_DIALOG: u32 = CUR_ACTIVE_DIALOG;
    pub const IS_IN_FIGHT: u32 = 0x0010_0000;
    pub const HALF_STEP_TIME: u32 = 0x0020_0000;
    pub const HIT_LEFT_HAND_NEXT: u32 = 0x0400_0000;
    /// SFSF `IS_IMPORTANT_DIALOG` (0x800000): the main-quest mark `SetDialogType{MainQuest}` sets
    /// and `RemoveDialog` leaves alone; the minimap draws such a figure's dot white (0x00A2D000).
    pub const IMPORTANT_DIALOG: u32 = 0x0080_0000;
    pub const IS_TALKING: u32 = 0x0040_0000;
    /// Following the figure in `master` (0x006B6D10; the battle check then takes the master's
    /// race unless this is set, FIG-JOB-T5).
    pub const FOLLOW: u32 = 0x0200_0000;
    /// Left alone by fights (`SetNoFightFlag`, `CGdsFigureSetVIP`, 0x006FCF14).
    pub const VIP: u32 = 0x1000_0000;
    /// SFSF `FOREST_SPIRIT` (0x0800_0000): set on a race-3 (elf) figure with ten trees within
    /// fifteen cells (0x0070116A); a covered unit under it takes 75 % of a blow (0x006E7170,
    /// RACE-01-19).
    pub const FOREST_SPIRIT: u32 = 0x0800_0000;
}

/// The melee weapon block (record +392, COMBAT-01): damage range, reach, speed, type, material.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub struct Weapon {
    pub min_damage: u16,
    pub max_damage: u16,
    pub min_range: u16,
    pub max_range: u16,
    /// Weapon speed in percent (100 = normal).
    pub speed: u16,
    pub kind: u16,
    pub material: u16,
}

/// One entry of a figure's hate table (record +445, ten entries; COMBAT-01-07).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct HateEntry {
    /// The enemy's figure id; 0 = empty slot.
    pub figure: u16,
    /// Above 10,000 the enemy is engaged (set to 12,000 when it hits or is hit).
    pub aggro: u16,
    /// Damage dealt, scaled by the victim's life (10,000 = the whole life bar).
    pub hate: u16,
}

/// Slots in the hate table.
pub const HATE_SLOTS: usize = 10;

/// The manual order a figure keeps while a player-ordered attack or cast is in force: what the
/// battle check resumes when the figure stands idle again (the engine's manual hit target mode,
/// 0x0075AECF: the AI's remembered target action). The figure returns to this target — the blow
/// or shot again, the walk after it, the cast again — while the target lives.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ManualOrder {
    /// The ordered target's figure slot.
    pub target: u16,
    /// The action the order runs: the blow (10000) or the spell's line (below 10000, 0x00679F40).
    pub action: u16,
    /// The action's sub-id: 1 for the blow, the spell id for a cast.
    pub sub: u16,
}

/// The figure kind of the current job record (`job.task`, record `+523 + 2`) that the engine gives
/// the avatar: the mark it finds the player's hero by (FIG-STAT-T5).
pub const KIND_AVATAR: u8 = 10;
/// The other kinds the engine's behaviour branches on (FIG-STAT-T5, FIG-JOB-03): a rune hero, an
/// ordinary unit-table figure, a summoned pet (0x00679F10's kind 12) and a merchant.
pub const KIND_HERO: u8 = 9;
pub const KIND_UNIT: u8 = 11;
pub const KIND_PET: u8 = 12;
pub const KIND_MERCHANT: u8 = 17;

/// "No action" in a job record's action word (`+14`): the engine's job reset writes it (0x006C4E70,
/// FIG-JOB-03), so a figure that has never been given an order carries it and not 0. The save's
/// figure record keeps the engine's word, and a world that left 0 would load back the 0xFFFF
/// (SAVE-01-T18).
pub const NO_ACTION: u16 = 0xFFFF;

/// One figure.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Figure {
    pub cell: Cell,
    pub destination: Cell,
    /// Ticks until the current job's handler runs again.
    pub countdown: u16,
    /// The walking step's carried fraction (1/65536 ticks).
    pub countdown_carry: u16,
    pub anim_length: u16,
    pub anim_carry: u16,
    pub activity: u8,
    /// How many friends retreated next to this figure since it last stood calm (record +17;
    /// the battle AI's retreat counter, 0x0075E350 / 0x0075E370, AI-01-20).
    pub retreat_count: u8,
    pub building: u16,
    pub flags: u32,
    pub race: u8,
    pub level: u8,
    /// Owning player; 0xFFFF = unused slot.
    pub owner: u16,
    pub npc_id: u32,
    /// Unit-data id (0 for the avatar, which is not built from the unit table).
    pub unit_id: u16,
    /// The CREATURE row (chunk 2005) the figure's body was made from (runtime `+0x208`, the save
    /// layout's +518): the creation stores the row's first word there (0x006F6082 ->
    /// 0x006B68D0) and 0x006B25A0 reads it back. A monument production's body carries the rune
    /// creature it was made from - not its unit row's own `CreoID`, which is 0 for the re-dressed
    /// units - and a re-kind (`ChangeUnit`, 0x00700C45) keeps the body's row while the unit id
    /// changes. The upgraded units' death effects (WORLD-01-5) read it: the midnight record's
    /// second word and the spider's body row. 0 for a figure without a creature row (the avatar,
    /// a bare script spawn) and for a record whose +518 was written before the field existed
    /// (an old save of ours; the death path falls back to the player's rune creature).
    pub creature: u16,
    pub stats: Stats,
    pub equipment: [u16; 16],
    /// The engine's fifteen action slots (record `+182`, 12 bytes each; SPELL-01-07, SPELL-01-50):
    /// the unit figures' spell bar with its recast stamps, the weapon actions (the blow, the
    /// second one-handed blow, the shot) and a worker's build actions. Empty slots are all `0xFF`.
    pub actions: [crate::spells::actions::FigureAction; 15],
    /// Raised by Raise Dead (record byte `505` bit 2, `0x006B6950(figure, 2)`; the spell table's
    /// `raised`): set on the corpse a Raise Dead used and the undead it rose; cleared when the
    /// slot is reused (the figure reset `0x006AE4B0`).
    pub raised: bool,
    /// The set effect the worn items give (record +690, the record's last byte; ITEM-01-6): 0
    /// for none, else a value of [`crate::items::set_effect`].
    pub set_bonus: u8,
    /// How many levels the figure has gained from kills (record +689, the byte before the set
    /// effect; SFSF `dwarf_rank`): a dwarf's kill raises it up to 5 (RACE-01-20).
    pub dwarf_rank: u8,
    /// The shortest and longest reach of the figure's current action (record +28 and +29): 1 and 1
    /// for a melee blow, 1 and the spell's range for a cast, 1 and 3 to talk (PATH-01-T4).
    pub range_min: u8,
    pub range_max: u8,
    /// The figure this one follows (record +30, a slot; 0 = none): set by `Follow` (0x006B6D10),
    /// read by the idle job (FIG-JOB-09).
    pub master: u16,
    /// The leader of the strategy group the figure belongs to (record +32; 0x006B6AC0, AI-01).
    pub group_leader: u16,
    /// The strategy AI's flag byte (record +510): bit 0 = alarmed (0x006B6720), bits 0x40 and
    /// 0x88 cleared by group changes and AI orders (AI-01).
    pub ai_flags: u8,
    /// The action-target byte (record +0x1A6, saved by the engine): 0 means "no action target".
    /// The clan alarm (0x006CB474, 0x006CB27C) and the small-group give-up (0x007642D2, through
    /// 0x006B68B0) clear it; the battle check decrements it (0x0075AECF) and writes 2/5 into it in
    /// the no-action arm of the decision (0x0075BB20). Ours writes only the clears (the other two
    /// writers are named in AI-01-30). No rule in the engine **or** here reads the byte, so it is
    /// neither hashed nor saved: a reload starts it at 0, as a fresh figure does.
    pub target_byte: u8,
    /// The seen-by-clan mask (record +0x201, a u32, saved by the engine): bit `clan & 0x1f` is set
    /// when a figure of that clan perceived this figure (battle AI slot 3, 0x006CB300 ORs
    /// `1 << clan`, 0x006CAE00 tests it). Slot 3 marks the bit once per (seen figure, clan); the
    /// engine's own test has no other caller, so nothing reads the mask, and ours neither hashes
    /// nor saves it (the next look re-marks it).
    pub seen_by_clans: u32,
    /// The hate table (record +445).
    pub hate: [HateEntry; HATE_SLOTS],
    pub melee: Weapon,
    /// The ranged weapon block (record +406, same layout as the melee block).
    pub ranged: Weapon,
    /// The figure's **head** (save-layout record +180, runtime +182, the u16 word right after the
    /// sixteen equipment words). The creation routine stores the creature row's `Head` here for a
    /// unit or hero figure (setter 0x006B6B30, read back by the script call `GetHead` 0x006B2850)
    /// and the creation choice for the avatar (0x006BA390); the renderer's head mesh is built from
    /// it. 0 = no head of its own (the shipped head table 2049 has the ids 1..32, so 0 is not a
    /// head). (FIG-STAT-T4 rule 6, FIG-STAT-437/-477, SAVE-01-17.)
    pub head: u16,
    /// Whether the figure's action list holds the ranged attack (type 0x2712, record +182):
    /// set when the item in slot 3 is a ranged weapon (item subcategory 12) with a damage row
    /// (0x006FF9F5; COMBAT-01-09).
    pub shoots: bool,
    /// Has the second one-handed weapon's action 0x2711 (dual wield, COMBAT-01-11): its blows
    /// come 25 % faster.
    pub dual_wields: bool,
    pub direction: Direction,
    pub last_direction: Direction,
    pub path_direction: Direction,
    pub path_wish: u8,
    pub path_code: PathCode,
    pub path_wait: u8,
    pub formation_walk_modifier: i8,
    /// The formation the figure belongs to (record +507, a `u16`; 0 for none). Runtime state of
    /// [`crate::formation::Formations`]: the engine's own field, written into the figure record
    /// beside the formation chunk `0x0E` (FORMATION-01-02).
    pub formation: u16,
    /// The clan the figure belongs to (record +509): what `ClanMember` counts (SCRIPT-01-T3).
    pub clan: u8,
    /// The rune-board place the figure was produced for (record +506, the engine's runtime
    /// `+0x1FC`, written by 0x006B6FB0 from the production command's place byte: a race
    /// monument's worker or unit carries its race place, a hero its hero place; RTS-01-44).
    /// 0 for every figure no monument made. Giving up the last monument that holds the place
    /// kills the figures of it (0x006BBA20).
    pub board_place: u8,
    /// The figure's own size, in percent (record +515, the u16 word). The engine stores the
    /// creature row's `Scaling` here at creation (creator 0x006F6082 -> setter 0x006B6FD0,
    /// which writes a `ushort` at runtime `+0x205` = the save layout's +515) and the draw reads
    /// it through 0x007DA4B0: 1.0 for a figure id below 0x100, else the word clamped to
    /// [0.5, 2.0] at 0.01 step. 0 means "not set" (a bare script spawn), drawn at 1.0.
    /// (FIG-STAT-T4 rule 6.)
    pub scale: u16,
    /// The good a worker carries (record +421; 3 log, 2 stone, 7 iron, 16 meat; RTS-01-06).
    pub good: u8,
    pub job: JobRecord,
    pub next_job: JobRecord,
    /// The goto to take up again after an interruption (record +625, runtime `+0x273`): the
    /// switch 0x006E2A50 empties it with every order it applies and stores the applied record in
    /// it for a goto in walking mode 2 (`GotoContinuous`). A fight on the way leaves it alone;
    /// the idle handlers and the arrival of job 6 copy it back ([`Figure::resume_previous_goto`]),
    /// and the goto's own arrival empties it (FIG-JOB-04).
    pub previous_job: JobRecord,
    /// Orders a Shift click put behind the current one, oldest first (INPUT-01-21). The engine
    /// keeps a Shift move order's remaining cells in the walk job's waypoint vector; OpenForce
    /// generalises that list to every order type. Not part of the engine record and not saved.
    pub order_queue: VecDeque<JobRecord>,
    /// The player's attack or cast order in force ([`ManualOrder`]): what the battle check
    /// resumes from idle. Cleared when the order's target dies, when a different order is
    /// given, and with a stop. Not part of the engine record and not saved.
    pub manual: Option<ManualOrder>,
    /// Hold position (H10, ours): the figure fights what comes into reach and never moves to
    /// fight, fall back or follow. Not part of the engine record and not saved.
    pub hold: bool,
    /// The follower role (H11, ours); `Auto` is the engine's behaviour. Not saved.
    pub role: crate::stance::FollowerRole,
    /// The attack-move or patrol route in force (H10, ours). Not saved.
    pub route: Option<crate::stance::Route>,
    /// How the figure comes to rest when it dies ([`CorpsePose`], FIG-JOB-14): seeded at the
    /// death tick; `None` while it lives and for a script vanish that never died. Not part of the
    /// engine record, so a loaded save draws a plain last frame until the figure dies again.
    pub corpse: Option<CorpsePose>,
}

/// Attribute block offsets in the engine record, in [`AttributeId::ALL`] order.
const ATTRIBUTE_OFFSETS: [usize; 17] = [
    40, 46, 52, 58, 64, 72, 78, 86, 94, 100, 106, 112, 118, 124, 130, 136, 142,
];

const MELEE_WEAPON: usize = 392;
const RANGED_WEAPON: usize = 406;
/// The action list: 15 entries of 12 bytes from record +182 (`{u16 type, u16 sub, u32, u32}`).
const ACTION_LIST: usize = 182;
const ACTION_SIZE: usize = 12;
const ACTION_SLOTS: usize = 15;
/// The action type of a shot with a ranged weapon (COMBAT-01-09).
pub const RANGED_ACTION: u16 = 0x2712;
/// The blow with the second one-handed weapon in slot 3 (COMBAT-01-10).
pub const DUAL_WIELD_ACTION: u16 = 0x2711;
const JOB_CURRENT: usize = 521;
const JOB_NEXT: usize = 573;
const JOB_PREVIOUS: usize = 625;

struct Reader<'a>(&'a [u8]);

impl Reader<'_> {
    fn u8(&self, at: usize) -> u8 {
        self.0.get(at).copied().unwrap_or(0)
    }
    fn u16(&self, at: usize) -> u16 {
        u16::from_le_bytes([self.u8(at), self.u8(at + 1)])
    }
    fn u32(&self, at: usize) -> u32 {
        u32::from_le_bytes([
            self.u8(at),
            self.u8(at + 1),
            self.u8(at + 2),
            self.u8(at + 3),
        ])
    }
    fn cell(&self, at: usize) -> Cell {
        Cell::new(self.u16(at), self.u16(at + 2))
    }
    fn weapon(&self, at: usize) -> Weapon {
        Weapon {
            min_damage: self.u16(at),
            max_damage: self.u16(at + 2),
            min_range: self.u16(at + 4),
            max_range: self.u16(at + 6),
            speed: self.u16(at + 8),
            kind: self.u16(at + 10),
            material: self.u16(at + 12),
        }
    }
    fn job(&self, at: usize) -> JobRecord {
        JobRecord {
            id: JobId(self.u16(at)),
            task: self.u8(at + 2),
            flags: self.u16(at + 4),
            pathing_mode: self.u8(at + 6),
            target: JobTarget {
                kind: self.u8(at + 7),
                index: self.u16(at + 8),
                x: self.u16(at + 10),
                y: self.u16(at + 12),
            },
            action_type: self.u16(at + 14),
            action_sub: self.u16(at + 16),
            walking_mode: self.u8(at + 28),
            walk_to: (self.u16(at + 30), self.u16(at + 32)),
        }
    }
}

struct Writer<'a>(&'a mut [u8]);

impl Writer<'_> {
    fn put(&mut self, at: usize, bytes: &[u8]) {
        if let Some(dst) = self.0.get_mut(at..at + bytes.len()) {
            dst.copy_from_slice(bytes);
        }
    }
    fn u8(&mut self, at: usize, v: u8) {
        self.put(at, &[v]);
    }
    fn u16(&mut self, at: usize, v: u16) {
        self.put(at, &v.to_le_bytes());
    }
    fn u32(&mut self, at: usize, v: u32) {
        self.put(at, &v.to_le_bytes());
    }
    fn cell(&mut self, at: usize, c: Cell) {
        self.u16(at, c.x);
        self.u16(at + 2, c.y);
    }
    fn weapon(&mut self, at: usize, w: &Weapon) {
        let words = [
            w.min_damage,
            w.max_damage,
            w.min_range,
            w.max_range,
            w.speed,
            w.kind,
            w.material,
        ];
        for (i, v) in words.into_iter().enumerate() {
            self.u16(at + 2 * i, v);
        }
    }
    fn job(&mut self, at: usize, j: &JobRecord) {
        self.u16(at, j.id.0);
        self.u8(at + 2, j.task);
        self.u16(at + 4, j.flags);
        self.u8(at + 6, j.pathing_mode);
        self.u8(at + 7, j.target.kind);
        self.u16(at + 8, j.target.index);
        self.u16(at + 10, j.target.x);
        self.u16(at + 12, j.target.y);
        self.u16(at + 14, j.action_type);
        self.u16(at + 16, j.action_sub);
        self.u8(at + 28, j.walking_mode);
        self.u16(at + 30, j.walk_to.0);
        self.u16(at + 32, j.walk_to.1);
    }
}

impl Figure {
    /// Write every modelled field into `record`, the inverse of [`Figure::from_engine_record`].
    /// Bytes the figure does not model are left as they are, so a record read from a save and
    /// written back keeps them (D13/D21c). `false` unless the slice is exactly one record. The
    /// corpse's rest pose ([`CorpsePose`], FIG-JOB-14) is ours and has no record bytes.
    pub fn write_engine_record(&self, record: &mut [u8]) -> bool {
        if record.len() != ENGINE_RECORD_SIZE {
            return false;
        }
        // The raise mark (runtime +0x1FB, save layout +0x1F9 = 505; 0x006B6950): bit 2 only,
        // the other bits of the byte stay as the record carried them.
        let mark = record.get(505).copied().unwrap_or(0);
        let new_mark = if self.raised { mark | 2 } else { mark & !2 };
        let mut w = Writer(record);
        w.cell(0, self.cell);
        w.cell(4, self.destination);
        w.u16(8, self.countdown);
        w.u16(10, self.countdown_carry);
        w.u16(12, self.anim_length);
        w.u16(14, self.anim_carry);
        w.u8(16, self.activity);
        w.u8(17, self.retreat_count);
        w.u16(18, self.building);
        w.u32(20, self.flags);
        w.u8(24, self.race);
        w.u8(25, self.level);
        w.u16(26, self.owner);
        w.u8(28, self.range_min);
        w.u8(29, self.range_max);
        w.u16(30, self.master);
        w.u16(32, self.group_leader);
        w.u32(34, self.npc_id);
        w.u16(38, self.unit_id);
        for (id, &at) in AttributeId::ALL.iter().zip(ATTRIBUTE_OFFSETS.iter()) {
            let a = self.stats.get(*id);
            w.u16(at, a.base);
            w.u16(at + 2, a.equip as u16);
            w.u8(at + 4, a.buff as u8);
            w.u8(at + 5, a.kind);
            if id.has_used() {
                w.u16(at + 6, a.used);
            }
        }
        for (slot, item) in self.equipment.iter().enumerate() {
            w.u16(148 + 2 * slot, *item);
        }
        // The head word sits right after the equipment (save layout +180; the runtime +182 of
        // 0x006B6B30 is the same word, two bytes on).
        w.u16(180, self.head);
        // A figure whose action slots were never filled (all `FigureAction::empty`, the default of
        // a freshly built world figure) keeps the carried record's slots: the engine's creation
        // list from `EngineDefaults` or the original's own list (SAVE-01-T6, SPELL-01-07).
        if !self
            .actions
            .iter()
            .all(|a| *a == crate::spells::actions::FigureAction::empty())
        {
            for (slot, action) in self.actions.iter().enumerate() {
                let at = ACTION_LIST + ACTION_SIZE * slot;
                w.u16(at, action.kind);
                w.u16(at + 2, action.id);
                w.u32(at + 4, action.self_until);
                w.u32(at + 8, action.other_until);
            }
        }
        w.u8(505, new_mark);
        for (slot, entry) in self.hate.iter().enumerate() {
            let at = 445 + 6 * slot;
            w.u16(at, entry.figure);
            w.u16(at + 2, entry.aggro);
            w.u16(at + 4, entry.hate);
        }
        w.weapon(MELEE_WEAPON, &self.melee);
        w.weapon(RANGED_WEAPON, &self.ranged);
        w.u8(421, self.good);
        w.u8(422, self.direction.index());
        w.u8(423, self.last_direction.index());
        w.u8(424, self.path_direction.index());
        w.u8(425, self.path_wish);
        w.u32(426, self.path_code.0);
        w.u8(430, self.path_wait);
        w.u8(506, self.board_place);
        w.u16(507, self.formation);
        w.u8(509, self.clan);
        w.u16(515, self.scale);
        // The creature row word (runtime +0x208, save layout +518): the creation's
        // 0x006B68D0 wrote it, 0x006B25A0 reads it back.
        w.u16(518, self.creature);
        w.u8(510, self.ai_flags);
        // The action-target byte (runtime +0x1A6) and the seen-by-clan mask (runtime +0x201,
        // AI-01-16): the engine's record carries both; the reader is the trace rig's record.
        w.u8(420, self.target_byte);
        w.u32(511, self.seen_by_clans);
        w.u8(517, self.formation_walk_modifier as u8);
        w.u8(689, self.dwarf_rank);
        w.u8(690, self.set_bonus);
        w.job(JOB_CURRENT, &self.job);
        w.job(JOB_NEXT, &self.next_job);
        w.job(JOB_PREVIOUS, &self.previous_job);
        true
    }

    /// Read the engine's figure record. `None` unless the slice is exactly one record.
    pub fn from_engine_record(bytes: &[u8]) -> Option<Figure> {
        if bytes.len() != ENGINE_RECORD_SIZE {
            return None;
        }
        let r = Reader(bytes);
        let mut stats = Stats::default();
        for (id, &at) in AttributeId::ALL.iter().zip(ATTRIBUTE_OFFSETS.iter()) {
            *stats.get_mut(*id) = Attribute {
                base: r.u16(at),
                equip: r.u16(at + 2) as i16,
                buff: r.u8(at + 4) as i8,
                kind: r.u8(at + 5),
                used: if id.has_used() { r.u16(at + 6) } else { 0 },
            };
        }
        let mut equipment = [0u16; 16];
        for (slot, item) in equipment.iter_mut().enumerate() {
            *item = r.u16(148 + 2 * slot);
        }
        let mut hate = [HateEntry::default(); HATE_SLOTS];
        for (slot, entry) in hate.iter_mut().enumerate() {
            let at = 445 + 6 * slot;
            *entry = HateEntry {
                figure: r.u16(at),
                aggro: r.u16(at + 2),
                hate: r.u16(at + 4),
            };
        }
        Some(Figure {
            cell: r.cell(0),
            destination: r.cell(4),
            countdown: r.u16(8),
            countdown_carry: r.u16(10),
            anim_length: r.u16(12),
            anim_carry: r.u16(14),
            activity: r.u8(16),
            retreat_count: r.u8(17),
            building: r.u16(18),
            flags: r.u32(20),
            race: r.u8(24),
            level: r.u8(25),
            owner: r.u16(26),
            npc_id: r.u32(34),
            unit_id: r.u16(38),
            head: r.u16(180),
            stats,
            equipment,
            dwarf_rank: r.u8(689),
            set_bonus: r.u8(690),
            range_min: r.u8(28),
            range_max: r.u8(29),
            master: r.u16(30),
            group_leader: r.u16(32),
            ai_flags: r.u8(510),
            target_byte: r.u8(420),
            seen_by_clans: r.u32(511),
            hate,
            actions: crate::spells::actions::actions_of(bytes),
            raised: r.u8(505) & 2 != 0,
            melee: r.weapon(MELEE_WEAPON),
            ranged: r.weapon(RANGED_WEAPON),
            shoots: (0..ACTION_SLOTS)
                .any(|i| r.u16(ACTION_LIST + ACTION_SIZE * i) == RANGED_ACTION),
            dual_wields: (0..ACTION_SLOTS)
                .any(|i| r.u16(ACTION_LIST + ACTION_SIZE * i) == DUAL_WIELD_ACTION),
            direction: Direction::new(r.u8(422)),
            last_direction: Direction::new(r.u8(423)),
            path_direction: Direction::new(r.u8(424)),
            path_wish: r.u8(425),
            path_code: PathCode(r.u32(426)),
            path_wait: r.u8(430),
            formation_walk_modifier: r.u8(517) as i8,
            formation: r.u16(507),
            clan: r.u8(509),
            board_place: r.u8(506),
            scale: r.u16(515),
            creature: r.u16(518),
            good: r.u8(421),
            job: r.job(JOB_CURRENT),
            next_job: r.job(JOB_NEXT),
            previous_job: r.job(JOB_PREVIOUS),
            order_queue: VecDeque::new(),
            manual: None,
            hold: false,
            role: crate::stance::FollowerRole::Auto,
            route: None,
            corpse: None,
        })
    }

    /// An unused table slot.
    pub fn is_free(&self) -> bool {
        self.owner == 0xFFFF
    }

    /// Whether one of the figure's action slots holds a blow, 10000 or 0x2711 (0x00679E30). The
    /// re-arm writes them (0x006FF9F5): 10000 for a slot-1 weapon with damage and for a hero's or
    /// the avatar's bare hands - each of which leaves a melee block with damage - and 0x2711 for
    /// a second one-handed weapon (SPELL-01-50).
    pub fn has_blow_action(&self) -> bool {
        self.dual_wields || self.melee.min_damage != 0 || self.melee.max_damage != 0
    }

    pub fn has_flag(&self, flag: u32) -> bool {
        self.flags & flag != 0
    }

    /// Whether the figure may never change its cell: a tower's shooter (flag
    /// [`figure_flags::TOWER`], 0x20000, which only the shooter's creation 0x006D9290 sets, with
    /// task 28 and job 142) for as long as it stands on its tower. The engine's walk-starting
    /// paths read the same flag (the stand-down 0x006F471A through 0x006FED30, the retreat
    /// 0x00762726, the AI rebuild 0x00677AD0) and its job 142 is neither a walking job
    /// (0x006E3B00) nor a swappable one (0x006E3D30). Every path in this crate that would
    /// walk, push, swap, place or teleport a figure asks this (RTS-01-13, "The shooter never
    /// moves"); the tower's fall clears the flag (0x006D85E0), which frees the figure.
    pub fn is_immobile(&self) -> bool {
        self.has_flag(figure_flags::TOWER) && !self.has_flag(figure_flags::DEAD)
    }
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

    /// SPELL-01-50 / SPELL-01-07: the action slots and the raise mark (record byte 505 bit 2)
    /// round-trip through the record; the mark's other bits stay as carried.
    #[test]
    fn the_action_slots_and_raise_mark_round_trip_in_the_record() {
        let mut raw = vec![0u8; ENGINE_RECORD_SIZE];
        raw[505] = 0xFD;
        let mut f = Figure::from_engine_record(&raw).unwrap();
        assert!(!f.raised);
        assert!(f.actions.iter().all(|a| a.kind == 0));
        f.raised = true;
        f.actions[1] = crate::spells::actions::FigureAction {
            kind: 9,
            id: 2461,
            self_until: 900,
            other_until: 950,
        };
        assert!(f.write_engine_record(&mut raw));
        assert_eq!(raw[505], 0xFF, "bit 2 set, the other bits kept");
        assert_eq!(raw[182 + 12], 9);
        let back = Figure::from_engine_record(&raw).unwrap();
        assert!(back.raised);
        assert_eq!(back.actions[1], f.actions[1]);
        assert_eq!(back.actions[1].self_until, 900);
        f.raised = false;
        assert!(f.write_engine_record(&mut raw));
        assert_eq!(raw[505], 0xFD, "bit 2 cleared, the other bits kept");
    }

    #[test]
    fn a_record_is_read_at_the_engine_offsets() {
        let mut raw = vec![0u8; ENGINE_RECORD_SIZE];
        raw[0..4].copy_from_slice(&[69, 0, 9, 1]); // cell (69, 265)
        raw[26..28].copy_from_slice(&1u16.to_le_bytes()); // owner 1
        raw[64..66].copy_from_slice(&25u16.to_le_bytes()); // life base 25
        raw[70..72].copy_from_slice(&10u16.to_le_bytes()); // life used 10
        raw[124..126].copy_from_slice(&30u16.to_le_bytes()); // black resistance 30
        raw[180..182].copy_from_slice(&8u16.to_le_bytes()); // the head word
        raw[422] = 3;
        raw[426..430].copy_from_slice(&0xACAA_A800u32.to_le_bytes());
        raw[515..517].copy_from_slice(&130u16.to_le_bytes()); // the record scale
        raw[521..523].copy_from_slice(&38u16.to_le_bytes());
        raw[525..527].copy_from_slice(&0x20u16.to_le_bytes());
        let f = Figure::from_engine_record(&raw).unwrap();
        assert_eq!(f.cell, Cell::new(69, 265));
        assert_eq!(f.owner, 1);
        assert_eq!(f.head, 8, "the head word right after the equipment");
        assert_eq!(f.stats.life().current(), 15);
        assert_eq!(f.stats.get(AttributeId::ResistBlack).base, 30);
        assert_eq!(f.direction, Direction::new(3));
        assert_eq!(f.path_code, PathCode(0xACAA_A800));
        assert_eq!(f.job.id, JobId::GOTO);
        assert_eq!(f.job.flags, 0x20);
        assert_eq!(f.scale, 130);
        assert!(Figure::from_engine_record(&raw[..100]).is_none());
    }

    /// The record scale (save layout +515, the engine's runtime `+0x205`) survives a write/read
    /// round trip at its own word (FIG-STAT-T4 rule 6); the formation walk modifier (+517) is a
    /// different byte.
    #[test]
    fn the_record_scale_round_trips_beside_the_formation_modifier() {
        let mut raw = vec![0u8; ENGINE_RECORD_SIZE];
        let mut f = Figure {
            scale: 175,
            formation_walk_modifier: -10,
            ..Figure::default()
        };
        assert!(f.write_engine_record(&mut raw));
        assert_eq!(u16::from_le_bytes([raw[515], raw[516]]), 175);
        assert_eq!(raw[517], (-10i8) as u8);
        let back = Figure::from_engine_record(&raw).unwrap();
        assert_eq!(back.scale, 175);
        assert_eq!(back.formation_walk_modifier, -10);
        // A default figure keeps 0 ("not set"): no scale is invented for a bare spawn; the save
        // path fills it with the engine's creation value (`EngineDefaults::apply_modelled`).
        assert_eq!(Figure::default().scale, 0);
        f.scale = 0;
        assert!(f.write_engine_record(&mut raw));
        assert_eq!(Figure::from_engine_record(&raw).unwrap().scale, 0);
    }

    /// The creature row word (save layout +518, the engine's runtime `+0x208`) survives a
    /// write/read round trip at its own word (WORLD-01-5): the creation's 0x006B68D0 wrote it,
    /// 0x006B25A0 reads it back, and the midnight record and the spider's body are built from it.
    #[test]
    fn the_creature_row_word_round_trips_at_518() {
        let mut raw = vec![0u8; ENGINE_RECORD_SIZE];
        let mut f = Figure {
            unit_id: 0x50F,
            creature: 0x1F4,
            ..Figure::default()
        };
        assert!(f.write_engine_record(&mut raw));
        assert_eq!(
            u16::from_le_bytes([raw[518], raw[519]]),
            0x1F4,
            "the creature row id sits at save layout +518"
        );
        let back = Figure::from_engine_record(&raw).unwrap();
        assert_eq!(back.creature, 0x1F4);
        // A figure without one (the avatar, a bare spawn, an old record's zero word) stays 0.
        assert_eq!(Figure::default().creature, 0);
        f.creature = 0;
        assert!(f.write_engine_record(&mut raw));
        assert_eq!(Figure::from_engine_record(&raw).unwrap().creature, 0);
    }

    #[test]
    fn cells_step_in_every_direction_and_stop_at_the_grid_edge() {
        let c = Cell::new(10, 10);
        assert_eq!(c.step(Direction::new(1)), Some(Cell::new(11, 9)));
        assert_eq!(Cell::new(0, 0).step(Direction::new(4)), None);
    }
}
