// SPDX-License-Identifier: GPL-3.0-or-later
//! The developer menu (`Ctrl+Insert`, OWNER-FINDINGS G1/J2; `docs/DEVMENU.md`). **Our tooling,
//! not engine behaviour.**
//!
//! Two kinds of rows, kept apart on purpose:
//!
//! * **Visual rows** (time of day, sun/moon/ambient light, wind, weather, rain/snow density, game
//!   speed) write presentation overrides that the renderer reads (`sf_render::devtweak`, the wind
//!   override, `scenario::set_weather`, `scenario::set_dev_hour`) or the app's fixed-step clock
//!   ([`speed_scale`]). The sim never reads them, so they cannot desynchronise a replay.
//! * **Sim rows** (fog, spawn, teleport, invincible, heal, XP, items, spells, copper, script
//!   flags, map travel) never touch the world from the UI. Pressing Enter queues a [`DevCommand`];
//!   the game applies the queue at the start of the next tick, before `World::step`, through the
//!   world's own public operations (the same ones scripts and orders use).
//!
//! Keyboard: Up/Down choose a row, Left/Right change it (Shift x10, Ctrl x100), digits type a
//! number, Enter runs an action, Escape or Ctrl+Insert closes. While it is open it takes every key.
//!
//! Mouse: click a row to choose it; the `-`/`+` buttons step a value (Shift x10, Ctrl x100), the
//! value box of a number is a slider (click or drag), a choice or switch changes on a click, an
//! action row runs on a click, the wheel or the bar at the right scrolls, `x` closes. The panel is
//! its own picture, drawn above every other layer (`LiveFrame::top`), at the left edge of the
//! window, and as tall as the window allows (it scrolls past that). While the pointer is over it,
//! the game sees the pointer as having left the window and gets none of its clicks or wheel; a
//! click anywhere else reaches the game as usual.
//!
//! The geometry is a pure function ([`layout::Layout`]) shared by the painter and the hit test;
//! the pick lists (spawnable units, existing maps) live in [`catalogue`], the sim commands in
//! [`commands`].

mod catalogue;
mod commands;
mod layout;
#[cfg(test)]
mod tests;

use super::*;
use catalogue::Pick;
use commands::{DevCommand, FogBackup};
use layout::{Hit, Layout, Rect, PAD};
use sf_render::marks::Overlay;
use std::sync::atomic::{AtomicU32, Ordering};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(usize)]
enum Id {
    VisualHead,
    Hour,
    Sun,
    Moon,
    Ambient,
    Shadow,
    WindDir,
    WindSpeed,
    Gust,
    Weather,
    Rain,
    Snow,
    Speed,
    FogHead,
    Fog,
    UnitHead,
    SpawnUnit,
    SpawnCount,
    SpawnOwner,
    SpawnDo,
    AvatarHead,
    TeleX,
    TeleY,
    TeleDo,
    Invincible,
    Heal,
    XpAmount,
    XpDo,
    ItemNumber,
    ItemCount,
    ItemDo,
    SpellNumber,
    SpellDo,
    Copper,
    CopperDo,
    WorldHead,
    Flag,
    FlagDo,
    Platform,
    PlatformDo,
    EconomyHead,
    GoodKind,
    GoodAmount,
    GoodDo,
    GoodFill,
    Gold,
    GoldDo,
    FastBuild,
    IgnoreReq,
}

enum Kind {
    Head,
    Num {
        min: f32,
        max: f32,
        step: f32,
        def: f32,
    },
    Choice(&'static [&'static str]),
    Toggle,
    Action,
}

const WEATHERS: &[&str] = &["auto", "clear", "overcast", "rain", "storm", "snow", "fog"];
/// The game-speed choices and the wall-time multiplier each names.
const SPEED_LABELS: &[&str] = &["0.25x", "0.5x", "1x", "2x", "4x", "8x"];
const SPEED_SCALES: [f32; 6] = [0.25, 0.5, 1.0, 2.0, 4.0, 8.0];
/// The choice the speed row opens on: `1x`.
const SPEED_DEFAULT: f32 = 2.0;

const fn num(min: f32, max: f32, step: f32, def: f32) -> Kind {
    Kind::Num {
        min,
        max,
        step,
        def,
    }
}

/// The rows, in `Id` order.
const ROWS: &[(Id, &str, Kind)] = &[
    (Id::VisualHead, "VISUAL (presentation only)", Kind::Head),
    (Id::Hour, "Time of day", num(-0.25, 23.75, 0.25, -0.25)),
    (Id::Sun, "Sun intensity", num(0.0, 4.0, 0.1, 1.0)),
    (
        Id::Moon,
        "Moon intensity",
        num(0.0, 4.0, 0.1, sf_render::devtweak::DEFAULT_MOON),
    ),
    (
        Id::Ambient,
        "Ambient light",
        num(0.0, 4.0, 0.1, sf_render::devtweak::DEFAULT_AMBIENT),
    ),
    (
        Id::Shadow,
        "Shadow strength",
        num(0.0, 2.0, 0.1, sf_render::devtweak::DEFAULT_SHADOW),
    ),
    (
        Id::WindDir,
        "Wind direction (deg)",
        num(0.0, 345.0, 15.0, 0.0),
    ),
    (
        Id::WindSpeed,
        "Wind strength",
        num(-1.0, 30.0, 1.0, sf_render::devtweak::DEFAULT_WIND_STRENGTH),
    ),
    (Id::Gust, "Wind gustiness", num(0.0, 1.0, 0.05, 0.35)),
    (Id::Weather, "Weather", Kind::Choice(WEATHERS)),
    (Id::Rain, "Rain intensity", num(-0.1, 1.0, 0.1, -0.1)),
    (Id::Snow, "Snow intensity", num(-0.1, 1.0, 0.1, -0.1)),
    (Id::Speed, "Game speed", Kind::Choice(SPEED_LABELS)),
    (Id::FogHead, "FOG (sim command)", Kind::Head),
    (Id::Fog, "Fog of war (off = reveal all)", Kind::Toggle),
    (Id::UnitHead, "SPAWN (sim command)", Kind::Head),
    (Id::SpawnUnit, "Unit", num(1.0, 65535.0, 1.0, 1.0)),
    (Id::SpawnCount, "Amount", num(1.0, 50.0, 1.0, 1.0)),
    (
        Id::SpawnOwner,
        "Owner (0 neutral, 1 you)",
        num(0.0, 15.0, 1.0, 1.0),
    ),
    (Id::SpawnDo, "> Spawn near avatar", Kind::Action),
    (Id::AvatarHead, "AVATAR (sim commands)", Kind::Head),
    (Id::TeleX, "Cell X", num(0.0, 1023.0, 1.0, 0.0)),
    (Id::TeleY, "Cell Y", num(0.0, 1023.0, 1.0, 0.0)),
    (Id::TeleDo, "> Teleport avatar", Kind::Action),
    (Id::Invincible, "Invincible", Kind::Toggle),
    (Id::Heal, "> Restore life and mana", Kind::Action),
    (
        Id::XpAmount,
        "XP amount",
        num(1.0, 1_000_000.0, 100.0, 1000.0),
    ),
    (Id::XpDo, "> Give XP", Kind::Action),
    (
        Id::ItemNumber,
        "Item / rune id",
        num(1.0, 65535.0, 1.0, 1.0),
    ),
    (Id::ItemCount, "Item count", num(1.0, 99.0, 1.0, 1.0)),
    (Id::ItemDo, "> Give item / rune", Kind::Action),
    (
        Id::SpellNumber,
        "Spell item id",
        num(1.0, 65535.0, 1.0, 1.0),
    ),
    (Id::SpellDo, "> Give spell", Kind::Action),
    (
        Id::Copper,
        "Copper",
        num(1.0, 10_000_000.0, 1000.0, 10_000.0),
    ),
    (Id::CopperDo, "> Give copper", Kind::Action),
    (Id::WorldHead, "WORLD (sim commands)", Kind::Head),
    (Id::Flag, "Script flag (cutscenes)", Kind::Choice(&[])),
    (Id::FlagDo, "> Set flag to 1", Kind::Action),
    (Id::Platform, "Map", num(1.0, 65535.0, 1.0, 1.0)),
    (Id::PlatformDo, "> Travel there (map start)", Kind::Action),
    (Id::EconomyHead, "ECONOMY (sim commands)", Kind::Head),
    (
        Id::GoodKind,
        "Goods kind (0 = all)",
        num(0.0, 255.0, 1.0, 0.0),
    ),
    (
        Id::GoodAmount,
        "Goods amount",
        num(1.0, 1_000_000.0, 100.0, 1000.0),
    ),
    (Id::GoodDo, "> Give goods", Kind::Action),
    (Id::GoodFill, "> Fill all goods", Kind::Action),
    (Id::Gold, "Gold", num(1.0, 400_000.0, 100.0, 100.0)),
    (Id::GoldDo, "> Give gold", Kind::Action),
    (Id::FastBuild, "Fast build and production", Kind::Toggle),
    (Id::IgnoreReq, "Ignore requirements", Kind::Toggle),
];

/// What "fill all goods" sets every good of the stock to (at least; richer stocks stay).
const FILL_GOODS: u32 = 99_999;
/// Copper in one gold (100 copper = 1 silver, 100 silver = 1 gold; `loot::split_copper`).
const COPPER_PER_GOLD: u32 = 10_000;

/// The dev menu's game-speed multiplier (1.0 unless the row changed it). The fixed-step
/// accumulator multiplies real time by it, so the sim runs that many times faster or slower in
/// wall time while its own tick stays the fixed 10 Hz (deterministic; interpolation and audio
/// read the same ticks, and the per-frame step count stays under the lag cap).
static SPEED_SCALE: AtomicU32 = AtomicU32::new(0x3F80_0000); // 1.0f32

/// The dev menu's game-speed multiplier (`FixedStep::advance`).
pub(super) fn speed_scale() -> f32 {
    f32::from_bits(SPEED_SCALE.load(Ordering::Relaxed))
}

fn set_speed_scale(v: f32) {
    SPEED_SCALE.store(v.clamp(0.25, 8.0).to_bits(), Ordering::Relaxed);
}

/// The menu's own state; no sim state lives here (the fog backup is the one snapshot, taken and
/// put back by the fog toggle).
pub(super) struct DevMenu {
    pub(super) open: bool,
    sel: usize,
    vals: Vec<f32>,
    typing: String,
    flags: Vec<String>,
    /// The spawnable units, the maps that exist, and the items and spells the tables name, with
    /// their names (items 3-5).
    units: Vec<Pick>,
    maps: Vec<Pick>,
    items: Vec<Pick>,
    spells: Vec<Pick>,
    /// The goods the stock holds, named from the goods table, with "all" as 0.
    goods: Vec<Pick>,
    /// The commands waiting for the next tick.
    pub(super) queue: Vec<DevCommand>,
    /// The visibility the fog toggle saved, put back when the fog is switched on again.
    fog_backup: Option<FogBackup>,
    note: String,
    /// Set when a visual row changed and the overrides need writing.
    visuals_dirty: bool,
    /// The first row the panel shows.
    scroll: usize,
    /// The pointer in window pixels, as the menu last saw it.
    cursor: Option<(i32, i32)>,
    /// Whether the pointer is over the panel (or dragging one of its controls).
    over: bool,
    /// The control the left button holds.
    drag: Option<Drag>,
    /// Buttons (left, middle, right) the menu took the press of: their release is the menu's too.
    swallow: [bool; 3],
    /// The panel's last picture for the layer above the HUD, with the key it was painted under
    /// (`DevMenu::picture_key`): an unchanged panel is not painted again (uiperf-r45).
    picture: Option<(u64, sf_render::ui_window::MarksLayer)>,
}

/// The index of a mouse button in [`DevMenu::swallow`].
fn button_slot(button: LiveButton) -> usize {
    match button {
        LiveButton::Left => 0,
        LiveButton::Middle => 1,
        LiveButton::Right => 2,
    }
}

/// What a held left button is dragging.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
enum Drag {
    Slider(usize),
    Scroll,
}

/// The pick lists the menu steps through, each with its names.
#[derive(Default)]
pub(super) struct Picks {
    pub(super) units: Vec<Pick>,
    pub(super) maps: Vec<Pick>,
    pub(super) items: Vec<Pick>,
    pub(super) spells: Vec<Pick>,
    pub(super) goods: Vec<Pick>,
}

impl Default for DevMenu {
    fn default() -> Self {
        let vals = ROWS
            .iter()
            .map(|(id, _, k)| match k {
                Kind::Num { def, .. } => *def,
                Kind::Toggle if *id == Id::Fog => 1.0,
                Kind::Choice(_) if *id == Id::Speed => SPEED_DEFAULT,
                _ => 0.0,
            })
            .collect();
        let sel = ROWS
            .iter()
            .position(|(_, _, k)| !matches!(k, Kind::Head))
            .unwrap_or(0);
        Self {
            open: false,
            sel,
            vals,
            typing: String::new(),
            flags: Vec::new(),
            units: Vec::new(),
            maps: Vec::new(),
            items: Vec::new(),
            spells: Vec::new(),
            goods: Vec::new(),
            queue: Vec::new(),
            fog_backup: None,
            note: String::new(),
            visuals_dirty: false,
            scroll: 0,
            cursor: None,
            over: false,
            drag: None,
            swallow: [false; 3],
            picture: None,
        }
    }
}

impl DevMenu {
    fn v(&self, id: Id) -> f32 {
        self.vals.get(id as usize).copied().unwrap_or(0.0)
    }

    fn set(&mut self, id: Id, v: f32) {
        if let Some(slot) = self.vals.get_mut(id as usize) {
            *slot = v;
        }
    }

    /// The pick list a row steps through, if it is a pick row.
    fn pick_list(&self, id: Id) -> Option<&[Pick]> {
        match id {
            Id::SpawnUnit => Some(&self.units),
            Id::Platform => Some(&self.maps),
            Id::ItemNumber => Some(&self.items),
            Id::SpellNumber => Some(&self.spells),
            Id::GoodKind => Some(&self.goods),
            _ => None,
        }
    }

    /// Open on the avatar's cell, the script's current flags, the pick lists; the fog toggle
    /// shows the fog's real state.
    pub(super) fn open_at(
        &mut self,
        avatar: Option<Cell>,
        flags: Vec<String>,
        picks: Picks,
        fog_on: bool,
        cursor: Option<(i32, i32)>,
    ) {
        self.open = true;
        self.typing.clear();
        self.cursor = cursor;
        self.over = false;
        self.drag = None;
        // The panel opens on its first row every time, so a scenario (or the owner) reaches a row
        // by Down presses; a scenario names the row it wants (`devmenu row TEXT`) rather than
        // counting, because an inserted row moves every count below it.
        self.sel = ROWS
            .iter()
            .position(|(_, _, k)| !matches!(k, Kind::Head))
            .unwrap_or(0);
        self.units = picks.units;
        self.maps = picks.maps;
        self.items = picks.items;
        self.spells = picks.spells;
        self.goods = picks.goods;
        if let Some(c) = avatar {
            self.set(Id::TeleX, f32::from(c.x));
            self.set(Id::TeleY, f32::from(c.y));
        }
        self.flags = flags;
        let len = self.flags.len() as f32;
        if self.v(Id::Flag) >= len {
            self.set(Id::Flag, 0.0);
        }
        self.set(Id::Fog, f32::from(u8::from(fog_on)));
        // The pick rows open on a valid entry (the catalogue steps through these).
        for id in [
            Id::SpawnUnit,
            Id::Platform,
            Id::ItemNumber,
            Id::SpellNumber,
            Id::GoodKind,
        ] {
            self.settle_pick(id);
        }
    }

    /// Put a pick row on a valid entry of its list when its value is not one (an empty list
    /// leaves the value alone).
    fn settle_pick(&mut self, id: Id) {
        let first = match self.pick_list(id) {
            Some(list) if !catalogue::contains(list, self.v(id) as u32) => {
                list.first().map(|p| p.id)
            }
            _ => None,
        };
        if let Some(first) = first {
            self.set(id, first as f32);
        }
    }

    fn is_action(&self, index: usize) -> bool {
        matches!(ROWS.get(index), Some((_, _, Kind::Action)))
    }

    fn step_selection(&mut self, dir: i32) {
        let n = ROWS.len() as i32;
        let mut i = self.sel as i32;
        loop {
            i = (i + dir).rem_euclid(n);
            if !matches!(ROWS.get(i as usize), Some((_, _, Kind::Head))) {
                break;
            }
        }
        self.sel = i as usize;
        self.typing.clear();
    }

    fn adjust(&mut self, dir: f32, mult: f32) {
        let Some((id, _, kind)) = ROWS.get(self.sel) else {
            return;
        };
        let id = *id;
        match kind {
            Kind::Num { min, max, step, .. } => {
                // The unit and map rows step through the valid entries only (items 4-5).
                if let Some(list) = self.pick_list(id) {
                    let v = catalogue::step(list, self.v(id), dir.signum() as i32);
                    self.set(id, v.clamp(*min, *max));
                } else {
                    let v = (self.v(id) + dir * step * mult).clamp(*min, *max);
                    // Keep values on the step grid (0.1 x 3 must not read 0.30000001).
                    let v = (v / step).round() * step;
                    self.set(id, v.clamp(*min, *max));
                }
            }
            Kind::Choice(list) => {
                let len = if id == Id::Flag {
                    self.flags.len()
                } else {
                    list.len()
                };
                if len > 0 {
                    let now = self.v(id) as i32;
                    self.set(id, (now + dir as i32).rem_euclid(len as i32) as f32);
                }
            }
            Kind::Toggle => {
                let on = self.v(id) == 0.0;
                self.set(id, f32::from(u8::from(on)));
                match id {
                    Id::Invincible => self.queue.push(DevCommand::Invincible(on)),
                    Id::Fog => self.queue.push(DevCommand::Fog(on)),
                    Id::FastBuild => self.queue.push(DevCommand::FastBuild(on)),
                    Id::IgnoreReq => self.queue.push(DevCommand::IgnoreRequirements(on)),
                    _ => {}
                }
            }
            _ => return,
        }
        self.touch(id);
        self.typing.clear();
    }

    /// Note that a row changed: a visual row asks for the overrides to be written again.
    fn touch(&mut self, id: Id) {
        if (id as usize) <= Id::Speed as usize {
            self.visuals_dirty = true;
        }
    }

    /// Choose a row (a header cannot be chosen).
    fn select(&mut self, index: usize) {
        if !matches!(ROWS.get(index), Some((_, _, Kind::Head)) | None) {
            self.sel = index;
            self.typing.clear();
        }
    }

    /// Put a number row where a slider fraction `0..1` points, on its step grid (a pick row lands
    /// on a valid entry).
    fn set_from_frac(&mut self, row: usize, frac: f32) {
        let Some((id, _, Kind::Num { min, max, step, .. })) = ROWS.get(row) else {
            return;
        };
        let id = *id;
        let picked = self
            .pick_list(id)
            .and_then(|list| catalogue::at_frac(list, frac));
        if let Some(v) = picked {
            self.set(id, (v as f32).clamp(*min, *max));
        } else {
            let v = min + frac.clamp(0.0, 1.0) * (max - min);
            self.set(id, ((v / step).round() * step).clamp(*min, *max));
        }
        self.touch(id);
        self.typing.clear();
    }

    /// A left click on part of the panel.
    fn click(&mut self, hit: Hit, shift: bool, ctrl: bool) {
        let mult = step_mult(shift, ctrl);
        let row = match hit {
            Hit::Row(i) | Hit::Dec(i) | Hit::Inc(i) | Hit::Value { row: i, .. } => i,
            Hit::Close => {
                self.close();
                return;
            }
            Hit::Outside | Hit::Panel | Hit::Scroll => return,
        };
        if matches!(ROWS.get(row), Some((_, _, Kind::Head)) | None) {
            return;
        }
        self.select(row);
        if self.is_action(row) {
            self.activate();
            return;
        }
        match hit {
            Hit::Dec(_) => self.adjust(-1.0, mult),
            Hit::Inc(_) => self.adjust(1.0, mult),
            Hit::Value { frac, .. } => {
                if matches!(ROWS.get(row), Some((_, _, Kind::Num { .. }))) {
                    self.set_from_frac(row, frac);
                    self.drag = Some(Drag::Slider(row));
                } else {
                    self.adjust(1.0, 1.0);
                }
            }
            _ => {}
        }
    }

    /// The pointer moved to `(x, y)` with the left button held on a control.
    fn drag_to(&mut self, layout: &Layout, x: i32, y: i32) {
        match self.drag {
            Some(Drag::Slider(row)) => self.set_from_frac(row, layout.value_frac(x)),
            Some(Drag::Scroll) => self.scroll = layout.scroll_for(y),
            None => {}
        }
    }

    /// Scroll the rows by `rows` (positive is down).
    fn scroll_by(&mut self, layout: &Layout, rows: i32) {
        let last = layout.total.saturating_sub(layout.shown) as i32;
        self.scroll = (layout.first as i32 + rows).clamp(0, last) as usize;
    }

    /// Whether the menu took the press of this button (so its release is the menu's too).
    fn swallowed(&self, button: LiveButton) -> bool {
        self.swallow
            .get(button_slot(button))
            .copied()
            .unwrap_or(false)
    }

    fn set_swallow(&mut self, button: LiveButton, taken: bool) {
        if let Some(slot) = self.swallow.get_mut(button_slot(button)) {
            *slot = taken;
        }
    }

    /// Close the panel and let go of what it held.
    fn close(&mut self) {
        self.open = false;
        self.drag = None;
        self.over = false;
    }

    /// Typed digits set the chosen number row (a pick row takes only a valid id). On a pick row
    /// letters and spaces search the entries' names: the first name holding the text is chosen.
    pub(super) fn text(&mut self, c: char) {
        if !self.open {
            return;
        }
        let Some((id, _, Kind::Num { .. })) = ROWS.get(self.sel) else {
            return;
        };
        let searchable = self.pick_list(*id).is_some();
        if !(c.is_ascii_digit() || (searchable && (c.is_alphabetic() || c == ' '))) {
            return;
        }
        let limit = if searchable { 24 } else { 8 };
        if self.typing.len() < limit {
            self.typing.push(c);
        }
        self.commit_typing();
    }

    fn commit_typing(&mut self) {
        let Some((id, _, Kind::Num { min, max, .. })) = ROWS.get(self.sel) else {
            return;
        };
        let (id, min, max) = (*id, *min, *max);
        let value = match self.pick_list(id) {
            Some(list) => catalogue::typed(list, &self.typing).map(|v| v as f32),
            None => self.typing.parse::<f32>().ok(),
        };
        if let Some(v) = value {
            self.set(id, v.clamp(min, max));
            self.touch(id);
        }
    }

    /// Queue what an action row asks for.
    fn activate(&mut self) {
        let Some((id, _, _)) = ROWS.get(self.sel) else {
            return;
        };
        let to_u16 = |v: f32| v.clamp(0.0, 65535.0) as u16;
        let cell = Cell::new(to_u16(self.v(Id::TeleX)), to_u16(self.v(Id::TeleY)));
        let command = match id {
            Id::SpawnDo => DevCommand::Spawn {
                unit: to_u16(self.v(Id::SpawnUnit)),
                count: to_u16(self.v(Id::SpawnCount)),
                owner: to_u16(self.v(Id::SpawnOwner)),
            },
            Id::TeleDo => DevCommand::Teleport(cell),
            Id::Heal => DevCommand::Heal,
            Id::XpDo => DevCommand::GiveXp(self.v(Id::XpAmount) as u32),
            Id::ItemDo => DevCommand::GiveItem {
                item: to_u16(self.v(Id::ItemNumber)),
                count: to_u16(self.v(Id::ItemCount)),
            },
            Id::SpellDo => DevCommand::GiveSpell(to_u16(self.v(Id::SpellNumber))),
            Id::CopperDo => DevCommand::GiveCopper(self.v(Id::Copper) as u32),
            Id::GoodDo => DevCommand::GiveGoods {
                good: (self.v(Id::GoodKind) as u32 != 0).then(|| self.v(Id::GoodKind) as u8),
                amount: self.v(Id::GoodAmount) as u32,
            },
            Id::GoodFill => DevCommand::FillGoods,
            Id::GoldDo => DevCommand::GiveCopper((self.v(Id::Gold) as u32) * COPPER_PER_GOLD),
            Id::FlagDo => match self.flags.get(self.v(Id::Flag) as usize) {
                Some(name) => DevCommand::SetFlag(name.clone()),
                None => {
                    self.note = "no script flags yet".to_string();
                    return;
                }
            },
            Id::PlatformDo => DevCommand::Travel {
                platform: self.v(Id::Platform) as u32,
            },
            _ => return,
        };
        self.note = format!("queued: {command:?}");
        self.queue.push(command);
    }

    /// One key press while the menu is open. Always consumed.
    pub(super) fn key(&mut self, key: LiveKey, shift: bool, ctrl: bool) {
        let mult = step_mult(shift, ctrl);
        match key {
            LiveKey::Escape => self.close(),
            LiveKey::Insert if ctrl => self.close(),
            LiveKey::Up => self.step_selection(-1),
            LiveKey::Down => self.step_selection(1),
            LiveKey::Left => self.adjust(-1.0, mult),
            LiveKey::Right => self.adjust(1.0, mult),
            LiveKey::Backspace => {
                self.typing.pop();
                if self.typing.is_empty() {
                    return;
                }
                self.commit_typing();
            }
            LiveKey::Enter => {
                if self.is_action(self.sel) {
                    self.activate();
                } else {
                    self.typing.clear();
                }
            }
            _ => {}
        }
    }

    /// The text of a row's value.
    fn value_text(&self, index: usize) -> String {
        let Some((id, _, kind)) = ROWS.get(index) else {
            return String::new();
        };
        let v = self.v(*id);
        match (kind, id) {
            (Kind::Head | Kind::Action, _) => String::new(),
            (Kind::Toggle, _) => if v != 0.0 { "on" } else { "off" }.to_string(),
            (Kind::Choice(_), Id::Flag) => self
                .flags
                .get(v as usize)
                .cloned()
                .unwrap_or_else(|| "(none yet)".to_string()),
            (Kind::Choice(list), _) => list.get(v as usize).copied().unwrap_or("?").to_string(),
            (_, Id::SpawnUnit) => catalogue::label(&self.units, v as u32),
            (_, Id::Platform) => catalogue::label(&self.maps, v as u32),
            (_, Id::ItemNumber) => catalogue::label(&self.items, v as u32),
            (_, Id::SpellNumber) => catalogue::label(&self.spells, v as u32),
            (_, Id::GoodKind) if v == 0.0 => "0 (all goods)".to_string(),
            (_, Id::GoodKind) => catalogue::label(&self.goods, v as u32),
            (_, Id::Hour) if v < 0.0 => "auto".to_string(),
            (_, Id::Hour) => format!("{:02}:{:02}", v as u32, (v.fract() * 60.0).round() as u32),
            (_, Id::WindSpeed | Id::Rain | Id::Snow) if v < 0.0 => "auto".to_string(),
            (_, Id::Sun | Id::Moon | Id::Ambient | Id::Shadow | Id::Gust | Id::Rain | Id::Snow) => {
                format!("{v:.2}")
            }
            _ => format!("{}", v as i64),
        }
    }

    /// Write the visual overrides when a visual row changed.
    pub(super) fn apply_visuals(&mut self) {
        if !self.visuals_dirty {
            return;
        }
        self.visuals_dirty = false;
        let hour = self.v(Id::Hour);
        crate::scenario::set_dev_hour((hour >= 0.0).then_some(hour));
        sf_render::devtweak::set_light_scales(
            self.v(Id::Sun),
            self.v(Id::Moon),
            self.v(Id::Ambient),
        );
        sf_render::devtweak::set_shadow_scale(self.v(Id::Shadow));
        let speed = self.v(Id::WindSpeed);
        if speed < 0.0 {
            sf_render::wind_reset();
        } else {
            let angle = self.v(Id::WindDir).to_radians();
            sf_render::set_wind_override(
                sf_render::environment::Wind {
                    direction: [angle.cos(), angle.sin()],
                    speed,
                },
                self.v(Id::Gust),
            );
        }
        let kind = WEATHERS
            .get(self.v(Id::Weather) as usize)
            .and_then(|n| sf_render::weather::WeatherKind::from_name(n));
        // The dev menu's weather is the director's top priority (RENDER-03-18): it pins over
        // a script's forced kind, which takes back over when the row returns to auto.
        sf_render::devtweak::set_weather(kind);
        let density = |v: f32| (v >= 0.0).then_some(v);
        sf_render::devtweak::set_precipitation(
            density(self.v(Id::Rain)),
            density(self.v(Id::Snow)),
        );
        let game_speed = SPEED_SCALES
            .get(self.v(Id::Speed) as usize)
            .copied()
            .unwrap_or(1.0);
        set_speed_scale(game_speed);
    }

    /// Everything the panel paints, as a key: while it is unchanged the kept picture is reused.
    /// The values and the row texts are hashed as they show, so a change of any of them repaints.
    fn picture_key(&self, viewport: (u32, u32)) -> u64 {
        use std::hash::{Hash, Hasher};
        let mut h = std::collections::hash_map::DefaultHasher::new();
        viewport.hash(&mut h);
        (self.sel, self.scroll, self.over, self.cursor).hash(&mut h);
        self.drag.hash(&mut h);
        self.typing.hash(&mut h);
        self.note.hash(&mut h);
        self.flags.hash(&mut h);
        for v in &self.vals {
            v.to_bits().hash(&mut h);
        }
        for index in 0..ROWS.len() {
            self.value_text(index).hash(&mut h);
        }
        h.finish()
    }

    /// Paint the panel into the top overlay.
    pub(super) fn draw(&self, overlay: &mut Overlay, face: &sf_render::hud::FontAtlas) {
        let m = Metrics::of(face);
        let size = (overlay.width() as i32, overlay.height() as i32);
        let l = Layout::new(size, &m, ROWS.len(), self.scroll);
        let hit = match self.cursor {
            Some((x, y)) if self.over => l.hit(x, y),
            _ => Hit::Outside,
        };
        let hot_row = match hit {
            Hit::Row(i) | Hit::Dec(i) | Hit::Inc(i) | Hit::Value { row: i, .. } => Some(i),
            _ => None,
        };
        let p = l.panel;
        let ink = |overlay: &mut Overlay, text: &str, x: i32, y: i32, colour: [u8; 3]| {
            overlay.text_left(face, text, x, y, colour);
        };
        // A button or box with a centred caption.
        let boxed = |overlay: &mut Overlay, r: Rect, text: &str, bg: [u8; 3], colour: [u8; 3]| {
            overlay.fill_rect(r.x, r.y, r.w, r.h, bg, 255);
            let tw = face.text_width(text) as i32;
            overlay.text_left(face, text, r.x + (r.w - tw) / 2, r.y + r.h / 2, colour);
        };
        overlay.fill_rect(p.x, p.y, p.w, p.h, [12, 15, 24], 255);
        for edge in [
            Rect {
                x: p.x,
                y: p.y,
                w: p.w,
                h: 1,
            },
            Rect {
                x: p.x,
                y: p.y + p.h - 1,
                w: p.w,
                h: 1,
            },
            Rect {
                x: p.x,
                y: p.y,
                w: 1,
                h: p.h,
            },
            Rect {
                x: p.x + p.w - 1,
                y: p.y,
                w: 1,
                h: p.h,
            },
        ] {
            overlay.fill_rect(edge.x, edge.y, edge.w, edge.h, [120, 140, 200], 255);
        }
        overlay.fill_rect(p.x + 1, p.y + 1, p.w - 2, l.line, [30, 40, 70], 255);
        ink(
            overlay,
            "DEV MENU",
            p.x + PAD,
            p.y + l.line / 2 + 1,
            [255, 224, 140],
        );
        let close_bg = if hit == Hit::Close {
            [150, 60, 60]
        } else {
            [96, 44, 52]
        };
        boxed(overlay, l.close, "x", close_bg, [255, 255, 255]);
        let hint_w = p.w - 2 * PAD;
        for (n, text) in [
            "Click a row, +/- or drag a value, wheel scrolls",
            "Keys: arrows (Shift x10, Ctrl x100), Enter, Esc",
        ]
        .into_iter()
        .enumerate()
        {
            let y = p.y + l.line * (n as i32 + 1) + l.line / 2;
            ink(
                overlay,
                &fit(face, text, hint_w),
                p.x + PAD,
                y,
                [170, 175, 190],
            );
        }
        for slot in 0..l.shown {
            let index = l.first + slot;
            let Some((id, label, kind)) = ROWS.get(index) else {
                break;
            };
            let r = l.row_rect(slot);
            let mid = r.y + r.h / 2;
            let selected = index == self.sel;
            let hot = hot_row == Some(index);
            let label_text = fit(face, label, l.label_w);
            match kind {
                Kind::Head => {
                    overlay.fill_rect(r.x, r.y, r.w, r.h, [22, 30, 54], 255);
                    ink(overlay, &label_text, l.label_x, mid, [150, 200, 255]);
                }
                Kind::Action => {
                    let bg = match (selected, hot) {
                        (_, true) => [58, 130, 80],
                        (true, false) => [48, 106, 68],
                        _ => [34, 82, 50],
                    };
                    overlay.fill_rect(r.x, r.y + 1, r.w, r.h - 2, bg, 255);
                    ink(overlay, &label_text, l.label_x, mid, [210, 255, 210]);
                }
                _ => {
                    if selected {
                        overlay.fill_rect(r.x, r.y, r.w, r.h, [50, 66, 116], 255);
                    } else if hot {
                        overlay.fill_rect(r.x, r.y, r.w, r.h, [30, 40, 72], 255);
                    }
                    ink(overlay, &label_text, l.label_x, mid, [235, 235, 235]);
                    let pair = match kind {
                        Kind::Num { .. } => ("-", "+"),
                        _ => ("<", ">"),
                    };
                    let button = |is: bool| if is { [92, 112, 172] } else { [52, 66, 108] };
                    let (dec, val, inc) = (l.dec_rect(slot), l.value_rect(slot), l.inc_rect(slot));
                    let white = [255, 255, 255];
                    if !matches!(kind, Kind::Toggle) {
                        let dec_hot = matches!(hit, Hit::Dec(i) if i == index);
                        let inc_hot = matches!(hit, Hit::Inc(i) if i == index);
                        boxed(overlay, dec, pair.0, button(dec_hot), white);
                        boxed(overlay, inc, pair.1, button(inc_hot), white);
                    }
                    overlay.fill_rect(val.x, val.y, val.w, val.h, [20, 25, 42], 255);
                    match kind {
                        Kind::Num { min, max, .. } => {
                            let frac = ((self.v(*id) - min) / (max - min)).clamp(0.0, 1.0);
                            let fill = (frac * val.w as f32).round() as i32;
                            overlay.fill_rect(val.x, val.y, fill, val.h, [46, 78, 134], 255);
                        }
                        Kind::Toggle if self.v(*id) != 0.0 => {
                            overlay.fill_rect(val.x, val.y, val.w, val.h, [40, 110, 60], 255);
                        }
                        _ => {}
                    }
                    if matches!(hit, Hit::Value { row, .. } if row == index) {
                        overlay.fill_rect(val.x, val.y, val.w, 1, [200, 210, 255], 255);
                        overlay.fill_rect(val.x, val.y + val.h - 1, val.w, 1, [200, 210, 255], 255);
                    }
                    let mut value = self.value_text(index);
                    if selected && !self.typing.is_empty() {
                        value.push('_');
                    }
                    let value = fit(face, &value, val.w - 4);
                    let tw = face.text_width(&value) as i32;
                    ink(
                        overlay,
                        &value,
                        val.x + (val.w - tw) / 2,
                        mid,
                        [255, 255, 255],
                    );
                }
            }
        }
        if let (Some(track), Some(thumb)) = (l.track, l.thumb()) {
            overlay.fill_rect(track.x, track.y, track.w, track.h, [26, 30, 48], 255);
            let grip = if self.drag == Some(Drag::Scroll) || hit == Hit::Scroll {
                [170, 190, 245]
            } else {
                [110, 130, 190]
            };
            overlay.fill_rect(thumb.x, thumb.y, thumb.w, thumb.h, grip, 255);
        }
        let y = l.rows_y + l.shown as i32 * l.line + l.line / 2 + 2;
        ink(
            overlay,
            &fit(face, &self.note, hint_w),
            p.x + PAD,
            y,
            [200, 200, 200],
        );
    }
}

/// How many steps a click or key moves a value: Shift x10, Ctrl x100.
fn step_mult(shift: bool, ctrl: bool) -> f32 {
    if ctrl {
        100.0
    } else if shift {
        10.0
    } else {
        1.0
    }
}

/// Cut `text` to `max_w` pixels, ending in `..` when it was cut.
fn fit(face: &sf_render::hud::FontAtlas, text: &str, max_w: i32) -> String {
    let wide = |t: &str| face.text_width(t) as i32;
    if wide(text) <= max_w {
        return text.to_string();
    }
    let mut cut = text.to_string();
    while !cut.is_empty() && wide(&format!("{cut}..")) > max_w {
        cut.pop();
    }
    format!("{cut}..")
}

/// The text sizes the layout depends on (pixels).
#[derive(Clone, Copy, Debug)]
struct Metrics {
    /// A row's height.
    line: i32,
    /// The widest label.
    label_w: i32,
    /// The width of a value box.
    value_w: i32,
}

impl Metrics {
    fn of(face: &sf_render::hud::FontAtlas) -> Self {
        let label_w = ROWS
            .iter()
            .map(|(_, l, _)| face.text_width(l))
            .max()
            .unwrap_or(0) as i32;
        Self {
            line: i32::from(face.table().line_height()) + 4,
            label_w,
            value_w: face.text_width("(none yet) mmmmmm") as i32,
        }
    }
}

impl Game {
    /// Ctrl+Insert opens and closes the menu.
    fn dev_menu_toggle(&mut self) {
        if self.devmenu.open {
            self.devmenu.close();
            return;
        }
        if self.in_cutscene() || self.post_mortem.is_some() {
            return;
        }
        let avatar = self.world.figure(self.hero).map(|f| f.cell);
        let flags = self
            .script
            .as_ref()
            .map(|s| s.global_vars().into_keys().collect())
            .unwrap_or_default();
        let picks = Picks {
            units: self.dev_unit_picks(),
            maps: self.dev_map_picks(),
            items: self.dev_item_picks(),
            spells: self.dev_spell_picks(),
            goods: self.dev_goods_picks(),
        };
        let fog_on = self.world.visibility.is_enabled();
        let cursor = self.cursor.map(|(x, y)| (x as i32, y as i32));
        self.devmenu.open_at(avatar, flags, picks, fog_on, cursor);
        // The economy switches show the world's real state (they live in the world, not here).
        if let Some(owner) = self.world.figure(self.hero).map(|f| f.owner) {
            let fast = self.world.rts.dev_fast_build.contains(&owner);
            let free = self.world.rts.dev_ignore_requirements.contains(&owner);
            self.devmenu.set(Id::FastBuild, f32::from(u8::from(fast)));
            self.devmenu.set(Id::IgnoreReq, f32::from(u8::from(free)));
        }
        self.dev_menu_follow();
    }

    /// The items with a name in the tables, by id, with the names the inventory shows (the
    /// same lookup as the item tooltips).
    fn dev_item_picks(&self) -> Vec<Pick> {
        self.ui.as_ref().map_or_else(Vec::new, |ui| {
            ui.named_items()
                .into_iter()
                .map(|(id, name)| Pick {
                    id: u32::from(id),
                    name,
                })
                .collect()
        })
    }

    /// The spell items (scrolls) with the spell each one teaches, by item id, with the spell's
    /// name the spellbook's tooltip shows.
    fn dev_spell_picks(&self) -> Vec<Pick> {
        self.ui.as_ref().map_or_else(Vec::new, |ui| {
            ui.spell_item_names()
                .into_iter()
                .map(|(id, name)| Pick {
                    id: u32::from(id),
                    name,
                })
                .collect()
        })
    }

    /// The goods kinds, named from the goods table (chunk 2044), with "all goods" as id 0.
    fn dev_goods_picks(&self) -> Vec<Pick> {
        let mut list = vec![Pick {
            id: 0,
            name: "all goods".to_string(),
        }];
        let texts = &self.rts.texts;
        list.extend(
            (1..sf_game::rts::goods::GOODS as u8)
                .filter(|g| texts.goods.contains_key(g))
                .map(|g| Pick {
                    id: u32::from(g),
                    name: texts.good(g),
                }),
        );
        list
    }

    /// The spawnable units of the world's unit table with their display names (J2 items 3-4).
    fn dev_unit_picks(&self) -> Vec<Pick> {
        let Some(units) = self.world.units.as_ref() else {
            return Vec::new();
        };
        units
            .unit_ids()
            .filter(|id| units.is_spawnable(*id))
            .map(|id| Pick {
                id: u32::from(id),
                name: self
                    .ui
                    .as_ref()
                    .and_then(|ui| ui.unit_name(id))
                    .unwrap_or_default()
                    .to_string(),
            })
            .collect()
    }

    /// The maps that exist, with their readable names (J2 item 5): the campaign platforms the
    /// shell found a `.map` file for.
    fn dev_map_picks(&self) -> Vec<Pick> {
        self.dev_maps
            .iter()
            .map(|(platform, title)| Pick {
                id: *platform,
                name: title.clone(),
            })
            .collect()
    }

    /// The panel's geometry for the window as the game last saw it (`None` without a HUD face).
    fn dev_layout(&mut self) -> Option<Layout> {
        let (width, height) = self.viewport;
        let scroll = self.devmenu.scroll;
        let face = self
            .ui
            .as_mut()
            .and_then(|ui| ui.hud_face(height, super::marks::FLOATER_FACE))?;
        Some(Layout::new(
            (width as i32, height as i32),
            &Metrics::of(face),
            ROWS.len(),
            scroll,
        ))
    }

    /// Scroll the panel so the chosen row is in view.
    fn dev_menu_follow(&mut self) {
        if let Some(layout) = self.dev_layout() {
            self.devmenu.scroll = layout.follow(self.devmenu.sel);
        }
    }

    /// The panel as a window-sized picture for the layer above the HUD; `None` when it is shut
    /// (or the HUD has no face to set text in).
    pub(super) fn devmenu_overlay(&mut self, viewport: (u32, u32)) -> Option<Overlay> {
        if !self.devmenu.open {
            return None;
        }
        let face = self
            .ui
            .as_mut()
            .and_then(|ui| ui.hud_face(viewport.1, super::marks::FLOATER_FACE))?;
        let mut overlay = Overlay::new(viewport.0, viewport.1);
        self.devmenu.draw(&mut overlay, face);
        Some(overlay)
    }

    /// The panel as the layer above the HUD (what the window takes). The picture is kept while
    /// nothing it shows has changed: a frame with the panel open and still costs no paint.
    pub(super) fn devmenu_layer(
        &mut self,
        viewport: (u32, u32),
    ) -> Option<sf_render::ui_window::MarksLayer> {
        if !self.devmenu.open {
            return None;
        }
        let key = self.devmenu.picture_key(viewport);
        if let Some((held, layer)) = &self.devmenu.picture {
            if *held == key {
                return Some(layer.clone());
            }
        }
        let layer = self.devmenu_overlay(viewport)?.into_layer();
        self.devmenu.picture = layer.clone().map(|l| (key, l));
        layer
    }

    /// Open the panel for the `--stress` bench (`OPENFORCE_STRESS_DEVMENU=1`), to time its frame cost.
    pub(crate) fn bench_open_devmenu(&mut self) {
        self.devmenu.open = true;
    }

    /// The dev menu's state for the scenario probes: whether it is open, the chosen row's label
    /// and value, and the queued command count.
    pub(crate) fn devmenu_probe(&self) -> serde_json::Value {
        let row = ROWS.get(self.devmenu.sel).map_or("", |(_, l, _)| *l);
        serde_json::json!({
            "open": self.devmenu.open,
            "row": row,
            "value": self.devmenu.value_text(self.devmenu.sel),
            "queued": self.devmenu.queue.len(),
        })
    }

    /// The menu's share of an input event: `None` when the menu took it, else the event the game
    /// goes on with (the pointer entering the panel reaches the game as leaving the window).
    pub(super) fn dev_menu_event(&mut self, event: LiveEvent) -> Option<LiveEvent> {
        match event {
            LiveEvent::Key {
                key: LiveKey::Insert,
                pressed: true,
            } if self.held.is(LiveKey::Ctrl) => {
                self.dev_menu_toggle();
                None
            }
            // The release of a press the menu took is the menu's, open or not (closing with the
            // `x` must not click what lies under it).
            LiveEvent::Button {
                button,
                pressed: false,
            } if self.devmenu.swallowed(button) => {
                self.devmenu.set_swallow(button, false);
                if button == LiveButton::Left {
                    self.devmenu.drag = None;
                }
                None
            }
            _ if !self.devmenu.open => Some(event),
            LiveEvent::Key { key, pressed } => {
                if pressed {
                    let (shift, ctrl) = (self.held.is(LiveKey::Shift), self.held.is(LiveKey::Ctrl));
                    if matches!(key, LiveKey::Shift | LiveKey::Ctrl) {
                        self.held.set(key, true);
                    } else {
                        self.devmenu.key(key, shift, ctrl);
                    }
                } else {
                    self.held.set(key, false);
                }
                self.devmenu.apply_visuals();
                self.dev_menu_follow();
                None
            }
            LiveEvent::Text(c) => {
                self.devmenu.text(c);
                self.devmenu.apply_visuals();
                None
            }
            // The raw travel of a held pointer belongs to the camera drag the game began (a press
            // outside the panel); the panel never sees a pointer that cannot move.
            LiveEvent::Motion { .. } => Some(event),
            LiveEvent::Focus(_) => {
                self.devmenu.drag = None;
                self.devmenu.swallow = [false; 3];
                Some(event)
            }
            LiveEvent::Cursor { .. }
            | LiveEvent::CursorLeft
            | LiveEvent::Button { .. }
            | LiveEvent::Wheel(_) => {
                let layout = self.dev_layout();
                self.dev_menu_mouse(event, layout.as_ref())
            }
        }
    }

    /// A pointer event while the menu is open. `layout` is the panel's geometry, `None` when it
    /// cannot be set (then nothing is over it).
    fn dev_menu_mouse(&mut self, event: LiveEvent, layout: Option<&Layout>) -> Option<LiveEvent> {
        let at = |menu: &DevMenu| match (layout, menu.cursor) {
            (Some(l), Some((x, y))) => l.hit(x, y),
            _ => Hit::Outside,
        };
        let (shift, ctrl) = (self.held.is(LiveKey::Shift), self.held.is(LiveKey::Ctrl));
        match event {
            LiveEvent::Cursor { x, y } => {
                let menu = &mut self.devmenu;
                menu.cursor = Some((x as i32, y as i32));
                if let Some(l) = layout {
                    menu.drag_to(l, x as i32, y as i32);
                }
                let over = menu.drag.is_some() || at(menu) != Hit::Outside;
                let was = std::mem::replace(&mut menu.over, over);
                menu.apply_visuals();
                match (over, was) {
                    (true, true) => None,
                    (true, false) => Some(LiveEvent::CursorLeft),
                    (false, _) => Some(event),
                }
            }
            LiveEvent::CursorLeft => {
                self.devmenu.cursor = None;
                self.devmenu.over = false;
                Some(event)
            }
            LiveEvent::Button {
                button,
                pressed: true,
            } => {
                let hit = at(&self.devmenu);
                if hit == Hit::Outside {
                    return Some(event);
                }
                self.devmenu.set_swallow(button, true);
                if button == LiveButton::Left {
                    match (hit, layout, self.devmenu.cursor) {
                        (Hit::Scroll, Some(l), Some((_, y))) => {
                            self.devmenu.scroll = l.scroll_for(y);
                            self.devmenu.drag = Some(Drag::Scroll);
                        }
                        _ => self.devmenu.click(hit, shift, ctrl),
                    }
                    self.devmenu.apply_visuals();
                }
                None
            }
            LiveEvent::Wheel(notches) => {
                match (at(&self.devmenu), layout) {
                    (Hit::Outside, _) => return Some(event),
                    (_, Some(l)) => {
                        let rows = -(notches * 3.0).round() as i32;
                        self.devmenu.scroll_by(l, rows);
                    }
                    _ => {}
                }
                None
            }
            // A release is handled before the menu is asked, and the rest is not pointer input.
            _ => Some(event),
        }
    }
}
