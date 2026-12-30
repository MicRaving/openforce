// SPDX-License-Identifier: GPL-3.0-or-later
//! The character, inventory and detail windows.

use super::bustanim::{TAG_INV_FACE, TAG_INV_HERO};
use super::*;

/// The interface mode of an open window page (`kUi_im*`, SCRIPT-02-05): the engine's constant
/// table order — equipment 0, spell book 1, rune board 2, plans 3, quest book 4, character 6.
/// `None` is `kUi_imNone` 8.
pub fn page_mode(page: Option<Page>) -> u32 {
    use sf_scriptapi::client::{
        WINDOW_CHARINFO, WINDOW_EQUIPMENT, WINDOW_NONE, WINDOW_PLANS, WINDOW_QUESTBOOK,
        WINDOW_RUNEBOARD, WINDOW_SPELLBOOK,
    };
    match page {
        Some(Page::Equipment) => WINDOW_EQUIPMENT,
        Some(Page::Spellbook) => WINDOW_SPELLBOOK,
        Some(Page::Runeboard) => WINDOW_RUNEBOARD,
        Some(Page::Plans) => WINDOW_PLANS,
        Some(Page::Questbook) => WINDOW_QUESTBOOK,
        Some(Page::CharInfo) => WINDOW_CHARINFO,
        None => WINDOW_NONE,
    }
}

impl GameUi {
    /// The interface mode the scripts see (`IsInventoryOpen(w)`, SCRIPT-02-05): the open window's
    /// page as the engine's `kUi_im*` number (`kUi_imEquipment` 0 .. `kUi_imCharInfo` 6, the
    /// merchant 5), else `kUi_imNone` 8 when nothing of the shell's is open. The bank (7) and the
    /// build menu have no page of their own in this shell.
    pub fn interface_mode(&self) -> u32 {
        if self.trade_open() {
            return sf_scriptapi::client::WINDOW_MERCHANT;
        }
        if !self.inventory_open {
            return sf_scriptapi::client::WINDOW_NONE;
        }
        page_mode(self.window.as_ref().map(|w| w.page()))
    }

    /// Whether the inventory's sort button draws its pressed face (the scenario probe).
    pub fn sort_pressed(&self) -> bool {
        self.window.as_ref().is_some_and(CharWindow::sort_pressed)
    }

    /// The control the window's last press holds (the scenario probe's diagnostic).
    pub fn held_name(&self) -> Option<&'static str> {
        self.window.as_ref().and_then(CharWindow::held_name)
    }

    /// Whether the equipment page is showing (the hero's dressed model is wanted).
    pub fn wants_inventory_hero(&self) -> bool {
        self.inventory_open
            && self
                .window
                .as_ref()
                .is_some_and(|w| matches!(w.page(), Page::Equipment | Page::CharInfo))
    }

    /// Whether the inventory's dressed hero and character faces should be made now: while the
    /// equipment or character page shows, and once before the window is first opened (O5-5: the
    /// avatar's and every waiting hero's model loaded on the press itself, 0.76-1.5 s on the
    /// retail Eloni save). The first open then finds its key and loads nothing.
    pub fn wants_inventory_dressing(&self) -> bool {
        self.wants_inventory_hero() || (!self.inv_hero_warm && self.window.is_some())
    }

    /// The worn items the equipment page's hero model was dressed for.
    pub fn inventory_hero_key(&self) -> Option<&[u16]> {
        self.inv_hero.as_ref().map(|(k, _)| k.as_slice())
    }

    /// How many character buttons the inventory shows (the avatar's and one per board place
    /// holding a hero rune, 0x009BF5D0).
    pub fn character_button_count(&self) -> usize {
        self.inv_characters.0.iter().filter(|p| **p).count()
    }

    /// Whom the equipment page's 3-D view was dressed for (the figure, or the board place's
    /// character for a waiting hero) and whether that picture is the one shown now.
    pub fn inventory_picture(&self) -> Option<(u16, bool)> {
        let (key, _) = self.inv_hero.as_ref()?;
        // The key is the 16 worn items, then the subject (the figure, or a waiting hero's
        // character) and its marker, then the board's (rune, summon) pairs.
        let at = 16;
        let shown = self
            .inv_pic
            .as_ref()
            .is_some_and(|(_, epoch)| *epoch == self.inv_epoch);
        key.get(at).map(|s| (*s, shown))
    }

    /// The character buttons of the inventory: which exist, which one is shown and the avatar's
    /// bust for its face (UI-01-79).
    pub fn set_inventory_characters(
        &mut self,
        present: [bool; sf_ui::charwin::CHARACTER_BUTTONS],
        subject: usize,
        avatar: Option<Bust>,
        board: [Option<Bust>; 5],
    ) {
        self.inv_characters = (present, subject);
        self.inv_avatar_bust = avatar;
        self.inv_board_busts = board;
        self.inv_epoch += 1;
        self.inv_face_pics.clear();
        self.inv_asked = None;
        self.touch_windows();
    }

    /// The figure a character button asked to show (the game selects it).
    pub fn take_select_request(&mut self) -> Option<u16> {
        self.select_request.take()
    }

    /// Set the equipment page's hero: the model dressed for the worn items `key`.
    pub fn set_inventory_hero(&mut self, key: Vec<u16>, bust: Option<Bust>) {
        // Another character: the last one's picture goes at once rather than standing beside
        // the new character's page until the new picture arrives (the key's subject, see
        // `inventory_picture`).
        let subject = |k: &[u16]| k.get(16..18).map(<[u16]>::to_vec);
        if self.inv_hero.as_ref().map(|(k, _)| subject(k)) != Some(subject(&key)) {
            if let Some(w) = self.window.as_mut() {
                w.set_hero_picture(None);
            }
        }
        self.inv_hero = Some((key, bust));
        self.inv_hero_warm = true;
        self.inv_pic = None;
        self.inv_epoch += 1;
        self.inv_face_pics.clear();
        self.inv_asked = None;
        self.touch_windows();
    }

    /// Give the UI the inventory panel's art and the item names it lists.
    pub fn set_inventory(&mut self, panel: Option<InventoryPanel>, names: BTreeMap<u16, String>) {
        self.inventory = panel;
        self.item_names = names;
        self.touch_windows();
    }

    /// What the character window needs besides the world: the unit catalogue (the equip action
    /// adds an item's stat words), the ability names, the item requirements and the hero's
    /// ability slots.
    pub fn set_character_data(
        &mut self,
        units: Option<std::sync::Arc<UnitCatalog>>,
        names: AbilityNames,
        reqs: BTreeMap<u16, Vec<(u8, u8, u8)>>,
        abilities: Vec<[u8; 3]>,
        name: String,
    ) {
        if !name.is_empty() {
            self.hero_name = name;
        }
        self.units = units;
        self.ability_names = names;
        self.item_reqs = reqs;
        self.abilities = abilities;
        self.touch_windows();
    }

    /// Open or close the inventory window (the HUD button, key I).
    pub fn toggle_inventory(&mut self) {
        // The merchant window is a page of the same window: the key closes it.
        if self.trade_open() {
            self.close_trade();
            return;
        }
        self.inventory_open = !self.inventory_open;
        if let Some(w) = self.window.as_mut() {
            w.drop_carried();
        }
        self.play_sound(if self.inventory_open {
            sf_sound::UiCue::MenuOpen
        } else {
            sf_sound::UiCue::MenuClose
        });
        self.menu_under = None;
        self.touch_windows();
    }

    /// Open the inventory window at its rune board page: a hero monument's empty place
    /// (0x00A4EDD0 -> the owner callback, hint 0x11DA "Open Runeboard"). An open window just
    /// turns to the page.
    pub fn open_runeboard(&mut self) {
        if self.trade_open() {
            self.close_trade();
        }
        if !self.inventory_open {
            self.toggle_inventory();
        }
        if let Some(w) = self.window.as_mut() {
            w.set_page(sf_ui::Page::Runeboard);
        }
        self.touch_windows();
    }

    /// Whether the inventory window is open.
    pub fn inventory_open(&self) -> bool {
        self.inventory_open
    }

    /// Whether any window of the shell is open: the inventory (its pages included), a loot
    /// window, the merchant, the travel list.
    pub fn any_window_open(&self) -> bool {
        self.inventory_open || self.loot_open() || self.trade_open() || self.travel_open()
    }

    /// Escape with windows open closes all of them at once (the inventory and its pages, a loot
    /// window, the merchant, the travel list); the cue plays once.
    pub fn close_all_windows(&mut self) {
        let trade = self.trade_open();
        let any = self.any_window_open();
        if trade {
            self.close_trade();
        }
        self.close_travel();
        self.loot = None;
        self.chest_open = None;
        self.inventory_open = false;
        if let Some(w) = self.window.as_mut() {
            w.drop_carried();
        }
        if any && !trade {
            self.play_sound(sf_sound::UiCue::MenuClose);
        }
        self.menu_under = None;
        self.touch_windows();
    }

    /// The wheel turned over the window: true when the window took it.
    pub fn wheel(&mut self, notches: f32) -> bool {
        // The open game menu is modal and owns the wheel (the Mods tab's list, ours).
        if self.menu_wheel(notches) {
            return true;
        }
        if let Some((x, y)) = self.pointer {
            if self.travel_wheel(x, y, notches) {
                return true;
            }
        }
        let (Some((x, y)), true) = (self.pointer, self.inventory_open) else {
            return false;
        };
        let Some(w) = self.window.as_mut() else {
            return false;
        };
        if !CharWindow::contains(x, y) {
            return false;
        }
        // A wheel step away from the user scrolls the lists up (ours, the save list's rule).
        w.wheel(x, y, -notches.round() as i32, &self.quest_data, &self.fonts);
        self.touch_windows();
        true
    }

    /// What the character window shows of the hero (FIG-STAT blocks, the inventory pages, the
    /// worn items, the ability slots).
    pub fn char_view(&self, world: &World, hero: u16) -> CharView {
        // A waiting hero on the rune board: its own page from the record and the store (no
        // figure; SCRIPT-02-16).
        if let Some(place) = self.waiting_hero_place(world, hero) {
            return self.waiting_hero_view(world, hero, place);
        }
        let subject = self.inventory_subject(world, hero);
        let Some(f) = world.figure(subject) else {
            return CharView::default();
        };
        let line = |id: AttributeId| {
            let a = f.stats.get(id);
            StatLine {
                base: i32::from(a.base),
                current: i32::from(a.max()),
            }
        };
        let mut view = CharView {
            name: if let Some(title) = Self::hero_title(world, subject) {
                title
            } else if self.hero_name.is_empty() {
                self.state(world, hero).name
            } else {
                self.hero_name.clone()
            },
            level: f.level,
            armor: i32::from(f.stats.get(AttributeId::Armor).max()),
            life: (f.stats.life.current(), i32::from(f.stats.life.max())),
            mana: (f.stats.mana.current(), i32::from(f.stats.mana.max())),
            stats: [
                line(AttributeId::Strength),
                line(AttributeId::Stamina),
                line(AttributeId::Dexterity),
                line(AttributeId::Agility),
                line(AttributeId::Intelligence),
                line(AttributeId::Wisdom),
                line(AttributeId::Charisma),
            ],
            resist: [
                line(AttributeId::ResistFire),
                line(AttributeId::ResistIce),
                line(AttributeId::ResistBlack),
                line(AttributeId::ResistMind),
            ],
            speed: [
                line(AttributeId::WalkSpeed),
                line(AttributeId::FightSpeed),
                line(AttributeId::CastSpeed),
            ],
            copper: world.loot.copper(f.owner),
            ..CharView::default()
        };
        for (i, w) in view.worn.iter_mut().enumerate() {
            *w = f.equipment.get(i).copied().unwrap_or(0);
        }
        let catalog = world.loot.catalog.as_ref();
        // The worn items' sets: three or more pieces of one set paint their doll slots blue
        // (0x009BD7F0, ITEM-01-13).
        for (i, item) in view.worn.into_iter().enumerate() {
            if item != 0 {
                if let Some(s) = view.worn_sets.get_mut(i) {
                    *s = catalog
                        .and_then(|c| c.item(item))
                        .map_or(0, |info| info.set_id);
                }
            }
        }
        for (i, item) in view.worn.into_iter().enumerate() {
            if item != 0 {
                if let (Some(n), Some(s)) = (view.worn_names.get_mut(i), view.worn_stats.get_mut(i))
                {
                    *n = self.item_name(item);
                    *s = self.item_stats(item, None);
                }
            }
        }
        // The hero's slots as the world holds them (they change when points are spent), else the
        // ones the app was given.
        let slots = match world.hero_record_of(subject) {
            Some(record) => &record.abilities[..],
            None => world.xp.abilities(f.owner).unwrap_or(&self.abilities),
        };
        let user = ItemUser::of_figure(f, slots.to_vec(), self.equip_mode_of(world, subject));
        view.equip_mode = user.equip_mode;
        // The new-ability picker greys a school once all its specialisations are learned: the
        // engine counts the school's learned specialisation lines and compares the count with
        // 0x00BFFD2E's entry (4, 4, 2, 3, 3, 3, 3; 0x009AA020, FIG-STAT-T10).
        for slot in slots.iter() {
            if (1..=7).contains(&slot[0]) && slot[1] != 0 && slot[2] > 0 {
                if let Some(c) = view.school_specs.get_mut(usize::from(slot[0])) {
                    *c = c.saturating_add(1);
                }
            }
        }
        for (i, item) in view.worn.into_iter().enumerate() {
            if item != 0 {
                if let Some(s) = view.worn_stats.get_mut(i) {
                    *s = self.item_stats_for(item, &user);
                }
            }
        }
        if let Some(inv) = world.loot.inventory(f.owner) {
            for (index, e) in inv.entries.iter().enumerate() {
                let info = catalog.and_then(|c| c.item(e.item));
                let page = if e.page != 0 {
                    e.page
                } else {
                    info.map_or(0, |i| i.page())
                };
                let wear = engine_wear(
                    catalog,
                    e.item,
                    info.filter(|i| i.kind == 1).map(|i| i.kind2),
                );
                let stats = self.item_stats_for(e.item, &user);
                // A scroll shows the tooltip of the spell it installs (chunk 2013).
                let spell_item = self
                    .units
                    .as_ref()
                    .filter(|_| page == sf_game::spellmemory::SCROLL_PAGE)
                    .and_then(|u| u.item_rules().changed(e.item))
                    .unwrap_or(e.item);
                let spell_stats = if spell_item == e.item {
                    stats.clone()
                } else {
                    self.item_stats_for(spell_item, &user)
                };
                view.pages.entry(page).or_default().push(ItemRow {
                    index,
                    slot: e.slot,
                    item: e.item,
                    count: e.count,
                    name: self.item_name(e.item),
                    usable: self.can_use(e.item, &user),
                    wear,
                    stats: stats.clone(),
                    tip: self
                        .item_spell_tips
                        .get(&spell_item)
                        .cloned()
                        .map(|mut t| {
                            // What the spell asks of the hero, each row marked ok or no.
                            if let Some(st) = &spell_stats {
                                t.rows.extend(self.condition_row(st));
                            }
                            t
                        })
                        .or_else(|| self.rune_tip(e.item, self.rune_usable(world, f.owner, e.item)))
                        .or_else(|| self.plan_tip(world, hero, e.item)),
                });
            }
        }
        for slots in view.pages.values_mut() {
            slots.sort_by_key(|r| r.slot);
        }
        // The character page lists the ability table's lines (the engine builds 17
        // `btAbility%u` arrows, 0x009A4610): an owned line raises, an unbought one is the
        // picker's learn row (0x0062FFD0; r63 e761b9f8). A point goes back through the down
        // arrows (r63 a58d2bc4's rules). The unbought lines are listed only while a point and
        // a slot are free (the learn context); otherwise the page shows the owned lines only,
        // as the original's screenshot does.
        view.learn_open = world
            .hero_progress_of(subject)
            .is_some_and(|p| p.ability_points > 0)
            && slots.iter().any(|s| s[0] == 0xFF);
        let lowerable = |a: [u8; 3]| -> bool {
            a[0] != 0xFF
                && a[2] > 0
                && (a[1] != 0
                    || !slots
                        .iter()
                        .any(|s| s[0] == a[0] && s[1] != 0 && s[2] > a[2] - 1))
        };
        let avatar = world.avatar_of(f.owner) == Some(subject);
        let ask_of = |school: u8, spec: u8, points: u8| -> Option<sf_ui::charwin::AbilityAsk> {
            let xp = world.xp.catalog.as_ref().filter(|_| avatar)?;
            let cap = xp.ability_max(f.level);
            let next_cap_level = (points == cap).then(|| {
                (f.level.saturating_add(1)..=u8::MAX)
                    .find(|l| xp.ability_max_row(*l) != Some(cap))
                    .unwrap_or(u8::MAX)
            });
            let attributes = xp
                .ability_condition(school, points.saturating_add(1))
                .map(|need| {
                    sf_game::experience::ABILITY_ATTRIBUTES
                        .iter()
                        .map(|id| (*id, u16::from(need.get(*id)), f.stats.get(*id).base))
                        .filter(|(_, need, _)| *need != 0)
                        .collect()
                })
                .unwrap_or_default();
            let school_level = slots
                .iter()
                .find(|s| s[0] == school && s[1] == 0)
                .map_or(0, |s| s[2]);
            Some(sf_ui::charwin::AbilityAsk {
                next_cap_level,
                attributes,
                school_leads: spec != 0 && points < school_level,
            })
        };
        let line_of = |school: u8, spec: u8| -> AbilityLine {
            let name = self.ability_names.get(school, spec);
            let owned = slots
                .iter()
                .enumerate()
                .find(|(_, a)| a[0] == school && a[1] == spec);
            if let Some((slot, a)) = owned {
                let raise = world.ability_raise(f.owner, slot);
                AbilityLine {
                    name,
                    points: a[2],
                    sub: spec != 0,
                    slot,
                    ability: (school, spec),
                    school: self.ability_names.get(school, 0),
                    ask: ask_of(school, spec, a[2]),
                    blocked: raise.as_ref().is_none_or(|r| !r.allowed),
                    owned: true,
                    lowerable: lowerable(*a),
                }
            } else {
                let learn = world.learn_ability(f.owner, school, spec);
                AbilityLine {
                    name,
                    points: 0,
                    sub: spec != 0,
                    slot: usize::MAX,
                    ability: (school, spec),
                    school: self.ability_names.get(school, 0),
                    ask: None,
                    blocked: learn.is_none_or(|r| !r.allowed),
                    owned: false,
                    lowerable: false,
                }
            }
        };
        // The page lists the hero's owned lines only (`characterinfo_original.png`); the new
        // lines are offered by the picker (`btNewAbility`, 0x009A4610), which lists the table's
        // named lines: the engine hides a box whose ability string is empty, and a line whose
        // text id names no string reads as the placeholder (school 0's eleven rows).
        let named = |school: u8, spec: u8| {
            let name = self.ability_names.get(school, spec);
            !name.is_empty() && !name.starts_with('<') && !name.starts_with('#')
        };
        view.abilities = self
            .ability_names
            .lines()
            .iter()
            .filter(|(school, spec)| {
                named(*school, *spec) && slots.iter().any(|a| a[0] == *school && a[1] == *spec)
            })
            .map(|(school, spec)| line_of(*school, *spec))
            .collect();
        // A predefined hero's points are the auto-set's: no arrows, no picker, no taking back
        // (ours: the down arrows are ours, UI-01-312).
        view.autoset_only = self.autoset_only;
        view.tutorial = self.tutorial;
        if view.autoset_only {
            view.learn_open = false;
            for line in &mut view.abilities {
                line.lowerable = false;
            }
        }
        view.learnable = if view.learn_open {
            self.ability_names
                .lines()
                .iter()
                .filter(|(school, spec)| named(*school, *spec))
                .map(|(school, spec)| line_of(*school, *spec))
                .collect()
        } else {
            Vec::new()
        };
        // The respec down arrows of the seven attributes: the base is above the creation
        // floor (World::lower_stat's rule).
        const SHEET_STATS: [AttributeId; 7] = [
            AttributeId::Strength,
            AttributeId::Stamina,
            AttributeId::Dexterity,
            AttributeId::Agility,
            AttributeId::Intelligence,
            AttributeId::Wisdom,
            AttributeId::Charisma,
        ];
        for (i, id) in SHEET_STATS.iter().enumerate() {
            if let Some(flag) = view.lowerable_stats.get_mut(i) {
                *flag =
                    i32::from(f.stats.get(*id).base) > i32::from(sf_game::World::BASE_ATTRIBUTE);
            }
        }
        if view.autoset_only {
            view.lowerable_stats = [false; 7];
        }
        if subject == hero {
            if let Some(p) = world.hero_progress_of(hero) {
                view.stat_points = p.stat_points;
                view.ability_points = p.ability_points;
            }
            view.xp = world.hero_xp_bar(hero).unwrap_or_default();
        }
        view.memory = world.spell_memory(f.owner, 0);
        // The rune board (HERO-01-01).
        let board = world.heroes.board(f.owner);
        view.runeboard = sf_ui::charwin::RuneBoardView {
            heroes: board.heroes,
            workers: board.workers,
            open: world.open_hero_slots_of(f.owner),
            summoned: std::array::from_fn(|i| world.summoned_hero(f.owner, i as u8).is_some()),
            held: std::array::from_fn(|i| {
                world.places_holding(f.owner, sf_game::heroes::worker_place_code(i as u8)) > 0
            }),
        };
        view.rune_tips = self.board_rune_tips(&view.runeboard);
        view
    }

    /// What the character window shows of a **waiting** hero (a rune on the board with no
    /// summon, SCRIPT-02-16): its record's name, level and stats, the worn set the store holds
    /// (the paperdoll's edits go through `World::equip_waiting_hero`), the owner's backpack and
    /// the record's ability slots.
    fn waiting_hero_view(&self, world: &World, hero: u16, place: u8) -> CharView {
        let owner = world.figure(hero).map_or(1, |f| f.owner);
        let character = u8::try_from(u16::from(place) + 1).unwrap_or(1);
        let Some(record) = world
            .heroes
            .records
            .get(&(owner, place))
            .cloned()
            .or_else(|| {
                world.heroes.catalog.as_ref().and_then(|c| {
                    let item = world
                        .heroes
                        .board(owner)
                        .heroes
                        .get(usize::from(place))
                        .copied()
                        .unwrap_or(0);
                    c.record_for(item)
                })
            })
        else {
            return CharView::default();
        };
        let worn = world
            .heroes
            .equipment
            .get(&(owner, character))
            .copied()
            .unwrap_or([0; 16]);
        // The sheet of the figure the summon would make (`World::hero_figure`: the record's
        // base words in `RECORD_STATS` order, the worn items, armour and Life/Mana derived).
        // Reading the record's words by position shifted every stat after Strength by one.
        let would_be = world.hero_figure(owner, place, &record);
        let line = |id: AttributeId| {
            let a = would_be.stats.get(id);
            StatLine {
                base: i32::from(a.base),
                current: i32::from(a.max()),
            }
        };
        let life_max = i32::from(would_be.stats.life.max());
        let mana_max = i32::from(would_be.stats.mana.max());
        let mut view = CharView {
            name: record.name.clone(),
            level: record.level,
            armor: i32::from(would_be.stats.get(AttributeId::Armor).max()),
            life: (life_max, life_max),
            mana: (mana_max, mana_max),
            stats: [
                line(AttributeId::Strength),
                line(AttributeId::Stamina),
                line(AttributeId::Dexterity),
                line(AttributeId::Agility),
                line(AttributeId::Intelligence),
                line(AttributeId::Wisdom),
                line(AttributeId::Charisma),
            ],
            resist: [
                line(AttributeId::ResistFire),
                line(AttributeId::ResistIce),
                line(AttributeId::ResistBlack),
                line(AttributeId::ResistMind),
            ],
            speed: [
                line(AttributeId::WalkSpeed),
                line(AttributeId::FightSpeed),
                line(AttributeId::CastSpeed),
            ],
            copper: world.loot.copper(owner),
            ..CharView::default()
        };
        let slots: Vec<[u8; 3]> = record.abilities.to_vec();
        let user = ItemUser {
            level: record.level,
            ..ItemUser::of_figure(&would_be, slots, self.equip_mode_at(world, owner, place))
        };
        view.equip_mode = user.equip_mode;
        for (i, item) in worn.iter().enumerate() {
            if let (Some(w), true) = (view.worn.get_mut(i), *item != 0) {
                *w = *item;
                if let (Some(n), Some(s)) = (view.worn_names.get_mut(i), view.worn_stats.get_mut(i))
                {
                    *n = self.item_name(*item);
                    *s = self.item_stats_for(*item, &user);
                }
            }
        }
        let catalog = world.loot.catalog.clone();
        if let Some(inv) = world.loot.inventory(owner) {
            for (index, e) in inv.entries.iter().enumerate() {
                let info = catalog.as_ref().and_then(|c| c.item(e.item));
                let page = if e.page != 0 {
                    e.page
                } else {
                    info.map_or(0, |i| i.page())
                };
                let wear = engine_wear(
                    catalog.as_ref(),
                    e.item,
                    info.filter(|i| i.kind == 1).map(|i| i.kind2),
                );
                let stats = self.item_stats_for(e.item, &user);
                let spell_item = self
                    .units
                    .as_ref()
                    .filter(|_| page == sf_game::spellmemory::SCROLL_PAGE)
                    .and_then(|u| u.item_rules().changed(e.item))
                    .unwrap_or(e.item);
                let spell_stats = if spell_item == e.item {
                    stats.clone()
                } else {
                    self.item_stats_for(spell_item, &user)
                };
                view.pages.entry(page).or_default().push(ItemRow {
                    index,
                    slot: e.slot,
                    item: e.item,
                    count: e.count,
                    name: self.item_name(e.item),
                    usable: self.can_use(e.item, &user),
                    wear,
                    stats: stats.clone(),
                    tip: self
                        .item_spell_tips
                        .get(&spell_item)
                        .cloned()
                        .map(|mut t| {
                            if let Some(st) = &spell_stats {
                                t.rows.extend(self.condition_row(st));
                            }
                            t
                        })
                        .or_else(|| self.rune_tip(e.item, self.rune_usable(world, owner, e.item)))
                        .or_else(|| self.plan_tip(world, hero, e.item)),
                });
            }
        }
        for page in view.pages.values_mut() {
            page.sort_by_key(|r| r.slot);
        }
        view.abilities = record
            .abilities
            .iter()
            .enumerate()
            .filter(|(_, a)| **a != [0xFF; 3])
            .map(|(slot, a)| AbilityLine {
                name: self.ability_names.get(a[0], a[1]),
                points: a[2],
                sub: a[1] != 0,
                slot,
                ability: (a[0], a[1]),
                school: self.ability_names.get(a[0], 0),
                ask: None,
                blocked: false,
                owned: true,
                // A waiting hero has no level-up points; nothing to take back here.
                lowerable: false,
            })
            .collect();
        view.memory = world.spell_memory(owner, character);
        view.hero_memory = character != 0;
        let board = world.heroes.board(owner);
        view.runeboard = sf_ui::charwin::RuneBoardView {
            heroes: board.heroes,
            workers: board.workers,
            open: world.open_hero_slots_of(owner),
            summoned: std::array::from_fn(|i| world.summoned_hero(owner, i as u8).is_some()),
            held: std::array::from_fn(|i| {
                world.places_holding(owner, sf_game::heroes::worker_place_code(i as u8)) > 0
            }),
        };
        view.rune_tips = self.board_rune_tips(&view.runeboard);
        view
    }

    /// An item's bonuses (chunk 2004) and weapon row (chunk 2015) for its tooltip; `None` when it
    /// has neither.
    ///
    /// With a wearer the weapon carries the numbers of his blows (0x009D1D30's brackets) and its
    /// effects their chance.
    pub(super) fn item_stats(&self, item: u16, user: Option<&ItemUser>) -> Option<ItemStats> {
        let def = self.units.as_ref()?.item(item)?;
        let w = |id: AttributeId| i32::from(def.stats.get(id as usize).copied().unwrap_or(0));
        let stats = ItemStats {
            armor: w(AttributeId::Armor),
            stats: [
                w(AttributeId::Strength),
                w(AttributeId::Stamina),
                w(AttributeId::Dexterity),
                w(AttributeId::Agility),
                w(AttributeId::Intelligence),
                w(AttributeId::Wisdom),
                w(AttributeId::Charisma),
            ],
            life: w(AttributeId::Life),
            mana: w(AttributeId::Mana),
            resist: [
                w(AttributeId::ResistFire),
                w(AttributeId::ResistIce),
                w(AttributeId::ResistBlack),
                w(AttributeId::ResistMind),
            ],
            speed: [
                w(AttributeId::WalkSpeed),
                w(AttributeId::FightSpeed),
                w(AttributeId::CastSpeed),
            ],
            weapon: def.weapon.map(|wp| WeaponStats {
                min: i32::from(wp.min_damage),
                max: i32::from(wp.max_damage),
                min_range: i32::from(wp.min_range),
                max_range: i32::from(wp.max_range),
                speed: i32::from(wp.speed),
                scaled: user.map(|u| (u.damage(wp.min_damage), u.damage(wp.max_damage))),
            }),
            two_handed: self
                .units
                .as_ref()
                .and_then(|u| u.item_rules().row(item))
                .is_some_and(|r| r.kind == 1 && r.kind2 == TWO_HANDED),
            robe: self
                .units
                .as_ref()
                .and_then(|u| u.item_rules().row(item))
                .is_some_and(|r| r.kind == 1 && r.kind2 == super::tooltips::ROBE),
            effects: def
                .weapon
                .and_then(|_| self.effect_texts.items.get(&item))
                .into_iter()
                .flatten()
                .map(|e| sf_ui::itemtip::WeaponEffect {
                    name: e.name.clone(),
                    chance: user.map(|u| {
                        sf_game::combat::enchant_chance(u.dexterity, u.intelligence, e.line)
                    }),
                    text: e.text.clone(),
                })
                .collect(),
            ..ItemStats::default()
        };
        (stats != ItemStats::default()).then_some(stats)
    }

    /// Whether a hero of `hero_level` with the ability `slots` may use an item (the equip check,
    /// ITEM-01-5: `sf-game`'s [`sf_game::items::ItemCatalog::requirements_met`]). Without the
    /// unit catalogue the table of chunk 2017 read at boot stands in, with every row an
    /// alternative.
    pub(super) fn can_use(&self, item: u16, user: &ItemUser) -> bool {
        let (hero_level, slots) = (user.level, user.slots.as_slice());
        if let Some(units) = self.units.as_ref() {
            let rules = units.item_rules();
            // The class gate of the hero path (0x009BCC30 -> 0x00668760) before the rows.
            let kind2 = rules.row(item).map_or(0, |r| r.kind2);
            return sf_game::items::creature_may_use(user.equip_mode, kind2)
                && rules.requirements_met(item, hero_level, slots);
        }
        let Some(reqs) = self.item_reqs.get(&item) else {
            return true;
        };
        reqs.iter().any(|(skill, sub, level)| {
            if *skill == 0 {
                hero_level >= *level
            } else {
                slots
                    .iter()
                    .any(|a| a[0] == *skill && a[1] == *sub && a[2] >= *level)
            }
        })
    }

    /// An item's tooltip data for this hero: [`GameUi::item_stats`] plus what the item asks of
    /// its wearer (marked met or not) and the set it belongs to (ITEM-01-5, -6). `None` when the
    /// item has nothing to say.
    pub(super) fn item_stats_for(&self, item: u16, user: &ItemUser) -> Option<ItemStats> {
        let mut stats = self.item_stats(item, Some(user)).unwrap_or_default();
        self.ask_conditions(item, Some(user), &mut stats);
        if let Some(rules) = self.units.as_ref().map(|u| u.item_rules()) {
            if let Some(set) = rules.row(item).map(|i| i.set).filter(|s| *s != 0) {
                if let Some(text) = self.set_texts.get(&set) {
                    stats.set = format!("{text} (3 pieces)");
                }
            }
        }
        (stats != ItemStats::default()).then_some(stats)
    }

    /// Fill in what `item` asks of its user (chunk 2017 in the words of 0x009DA530); without a
    /// user every entry counts as met.
    pub(super) fn ask_conditions(&self, item: u16, user: Option<&ItemUser>, stats: &mut ItemStats) {
        let Some(rules) = self.units.as_ref().map(|u| u.item_rules()) else {
            return;
        };
        let rows: Vec<sf_ui::itemtip::Condition> = rules
            .requirements(item)
            .iter()
            .map(|r| sf_ui::itemtip::Condition {
                school: r.skill,
                sub: r.sub,
                level: r.level,
                name: if r.skill == 0 {
                    self.ui_word(0x1149)
                } else {
                    self.ability_names.get(r.skill, 0)
                },
                sub_name: if r.skill == 0 || r.sub == 0 {
                    String::new()
                } else {
                    self.ability_names.get(r.skill, r.sub)
                },
                met: user.is_none_or(|u| {
                    if r.skill == 0 {
                        u.level >= r.level
                    } else {
                        u.slots
                            .iter()
                            .any(|a| a[0] == r.skill && a[1] == r.sub && a[2] >= r.level)
                    }
                }),
            })
            .collect();
        stats.requires =
            sf_ui::itemtip::condition_entries(&rows, &[self.ui_word(0x1993), self.ui_word(0x1992)]);
        stats.requires_all = rules
            .row(item)
            .is_some_and(|i| i.flags & sf_game::items::flags::ALL_REQUIREMENTS != 0);
    }

    /// The Conditions line of an item (0x009D1D30, 0x009D77F0) in the install's words.
    pub(super) fn condition_row(&self, stats: &ItemStats) -> Option<sf_ui::tooltip::StatRow> {
        sf_ui::itemtip::condition_row(stats, &self.window.as_ref()?.tip_words())
    }

    /// The `EquipMode` of the creature on the owner's hero place `place` (0x009C06B0: the board
    /// item's `CreoID`, then chunk 2005): 0 for an empty place or an unknown creature.
    pub(super) fn equip_mode_at(&self, world: &World, owner: u16, place: u8) -> u8 {
        let board = world.heroes.board(owner);
        board
            .heroes
            .get(usize::from(place))
            .and_then(|item| self.units.as_ref()?.item_rules().creature(*item))
            .and_then(|creo| self.rune_catalog.as_ref()?.creatures.get(&creo))
            .map_or(0, |c| c.equip_mode)
    }

    /// The same for a figure: the avatar (character 0) answers 1 and is never gated.
    pub(super) fn equip_mode_of(&self, world: &World, figure: u16) -> u8 {
        world
            .hero_slot_of(figure)
            .map_or(1, |(owner, place)| self.equip_mode_at(world, owner, place))
    }

    /// The rune-board place of the **waiting** hero the character pages show: the place the
    /// player picked with its character button while it holds a hero rune and no summon. The
    /// check is lazy, so taking the rune or summoning the hero drops the selection.
    pub(crate) fn waiting_hero_place(&self, world: &World, hero: u16) -> Option<u8> {
        let owner = world.figure(hero)?.owner;
        let place = self.inv_waiting?;
        let holds_rune = world
            .heroes
            .board(owner)
            .heroes
            .get(usize::from(place))
            .copied()
            .unwrap_or(0)
            != 0;
        (holds_rune && world.summoned_hero(owner, place).is_none()).then_some(place)
    }

    /// The character the inventory window shows (HERO-01-12): the selected figure when it is
    /// one of the player's characters (a summoned hero), else the avatar. The backpack is the
    /// owner's either way; the worn set, stats and doll are the character's.
    pub(crate) fn inventory_subject(&self, world: &World, hero: u16) -> u16 {
        let owner = world.figure(hero).map(|f| f.owner);
        self.selected
            .filter(|s| *s != hero)
            .filter(|s| {
                world
                    .figure(*s)
                    .is_some_and(|f| !f.is_free() && Some(f.owner) == owner)
                    && world.hero_record_of(*s).is_some()
            })
            .unwrap_or(hero)
    }

    /// The item-move sample of a worn-slot change (`SOUND-01-24`, SOUND-01-37): the
    /// client's answer to the equip command (`0x1F4D`, `0x009786C0`) plays
    /// `kUiSoundEquipmentDrop` (`ui_default_drop.wav`) for every destination page 1..8, so
    /// putting an item on (a worn slot 2..7) and taking one off (page 1) sound the same. The
    /// **character** move (`Command::EquipCharacter`/`UnequipCharacter`, a recorded hero and the
    /// waiting hero's store edit) is answered at the sim: `Game::absorb_answers` plays
    /// `sf_sound::UiCue::equip_answer_cue` on the command's result, so its refusal is the
    /// engine's error sample. A move that has no answer channel yet (`Command::EquipAvatar`, the
    /// paperdoll edit of a figure with no character record) plays this cue at the window, as
    /// before.
    fn equip_cue(&mut self, wearing: bool) {
        let page = if wearing { 2 } else { 1 };
        if let Some(cue) = sf_sound::UiCue::move_cue(page) {
            self.play_sound(cue);
        }
    }

    /// The item-move sample of `page` (`SOUND-01-24`): the engine's answer switch.
    pub(super) fn page_cue(&mut self, page: u8) {
        if let Some(cue) = sf_sound::UiCue::move_cue(page) {
            self.play_sound(cue);
        }
    }

    /// Carry out what the character window asked: wear, take off or destroy an item. The worn
    /// item goes back to the backpack; the stat words follow (`UnitCatalog::equip`).
    pub(crate) fn apply_char_event(&mut self, world: &World, hero: u16, event: CharEvent) {
        let Some(owner) = world.figure(hero).map(|f| f.owner) else {
            return;
        };
        if let CharEvent::SelectCharacter(i) = event {
            // A character button: the window follows the selection of that character. A place
            // that holds a hero rune but no summon shows the **waiting** hero: its paperdoll
            // edits go through the store (`equip_waiting_hero`, SCRIPT-02-16).
            self.inv_waiting = None;
            self.select_request = None;
            match i {
                0 => self.select_request = Some(hero),
                k => {
                    if let Ok(place) = u8::try_from(k - 1) {
                        if let Some(figure) = world.summoned_hero(owner, place) {
                            self.select_request = Some(figure);
                        } else if world
                            .heroes
                            .board(owner)
                            .heroes
                            .get(usize::from(place))
                            .copied()
                            .unwrap_or(0)
                            != 0
                        {
                            self.inv_waiting = Some(place);
                        }
                    }
                }
            }
            self.touch_windows();
            return;
        }
        // The waiting hero's paperdoll: the move runs on the store (DB `0x7DA`, character
        // `place + 1`), no figure (SCRIPT-02-16).
        if matches!(event, CharEvent::Equip { .. } | CharEvent::Unequip { .. }) {
            if let Some(place) = self.waiting_hero_place(world, hero) {
                match event {
                    CharEvent::Equip { index, slot } => {
                        let item = world
                            .loot
                            .inventory(owner)
                            .and_then(|inv| inv.entries.get(index))
                            .map(|e| e.item);
                        if let Some(item) = item {
                            // The move's sample plays on the answer (SOUND-01-37):
                            // Game::absorb_answers plays it for the waiting hero's store edit
                            // too (the same `CommandResult::Equip`).
                            self.pending.push(sf_game::Command::EquipWaitingHero {
                                owner,
                                place,
                                slot,
                                item,
                            });
                        }
                    }
                    CharEvent::Unequip { slot } => {
                        self.pending.push(sf_game::Command::UnequipWaitingHero {
                            owner,
                            place,
                            slot,
                        });
                    }
                    _ => {}
                }
                self.touch_windows();
                return;
            }
        }
        // The level-up points (FIG-STAT-T6): a `+` on a stat or an ability line.
        match event {
            CharEvent::SpendStat { stat } => {
                self.pending.push(sf_game::Command::SpendStat {
                    owner,
                    stat: u8::try_from(stat).unwrap_or(u8::MAX),
                });
                self.touch_windows();
                return;
            }
            CharEvent::SpendAbility { slot } => {
                self.pending.push(sf_game::Command::SpendAbility {
                    owner,
                    slot: u16::try_from(slot).unwrap_or(u16::MAX),
                });
                self.touch_windows();
                return;
            }
            CharEvent::LowerStat { stat } => {
                self.pending.push(sf_game::Command::LowerStat {
                    owner,
                    stat: u8::try_from(stat).unwrap_or(u8::MAX),
                });
                self.touch_windows();
                return;
            }
            CharEvent::LowerAbility { slot } => {
                self.pending.push(sf_game::Command::LowerAbility {
                    owner,
                    slot: u16::try_from(slot).unwrap_or(u16::MAX),
                });
                self.touch_windows();
                return;
            }
            CharEvent::LearnAbility { school, spec } => {
                self.pending.push(sf_game::Command::LearnAbility {
                    owner,
                    school,
                    spec,
                });
                self.touch_windows();
                return;
            }
            CharEvent::AutoSetPoints => {
                // The auto-set click (0x009AA210): the world spends the points towards the
                // level's sheet of the session's kit (UI-01-305).
                self.pending.push(sf_game::Command::AutoSetPoints {
                    owner,
                    build: self.autoset_build,
                });
                self.touch_windows();
                return;
            }
            CharEvent::PlaceRune { item, slot } => {
                // A rune onto the rune board (HERO-01-01): without a slot the apply takes the
                // first place the rune fits, from the world it applies to (MP-01-17).
                self.pending
                    .push(sf_game::Command::PlaceRune { owner, item, slot });
                // Page 16 is the board, 17..23 the hero/worker places (`ITEM-01-11`); the answer's
                // page picks the drop sample (`SOUND-01-24`).
                self.page_cue(if slot.is_some() { 0x11 } else { 0x10 });
                self.touch_windows();
                return;
            }
            CharEvent::TakeRune { slot } => {
                self.pending
                    .push(sf_game::Command::TakeRune { owner, slot });
                // A rune carried back to the bag is an item pick-up: its own page (16) takes the
                // default take sample.
                self.play_sound(sf_sound::UiCue::take_cue(0x10));
                self.touch_windows();
                return;
            }
            CharEvent::UnbindPlace { place } => {
                // A board rune dragged out of the window: the board's drop (0x009C3E70) posts
                // `0xFBF`, the player takes the place off the board (RTS-01-137,
                // `World::unbind_monument_place`). The sim refuses a place none of the player's
                // specials holds, so a wrong drop does nothing.
                self.pending.push(sf_game::Command::UnbindMonumentPlace {
                    player: owner,
                    place,
                });
                self.touch_windows();
                return;
            }
            CharEvent::LearnSpell { .. }
            | CharEvent::Memorise { .. }
            | CharEvent::MoveMemory { .. }
            | CharEvent::Forget { .. } => {
                self.apply_spell_event(world, hero, owner, event);
                return;
            }
            CharEvent::BoardMessage(id) => {
                // 0x009C3E70's guards post their UI strings (0x1BAA: the place's hero lives;
                // 0x1B9C: a special holds the worker place) and the rune stays on the board
                // (HERO-01-19). The window shows the engine's own text on the notice line.
                let text = self.ui_word(id);
                if !text.is_empty() {
                    self.set_notice(text);
                }
                self.touch_windows();
                return;
            }
            CharEvent::LearnPlan { item } => {
                // A plan scroll found later goes onto the board (RTS-01-17). The answer
                // (0x1F4D, 0x009786C0) plays the sound: the board page's on a learned scroll,
                // the error sound when the board holds the plan already.
                self.pending
                    .push(sf_game::Command::LearnPlan { owner, item });
                self.touch_windows();
                return;
            }
            _ => {}
        }
        // Wear or take off: the character the window shows (the avatar or the selected summoned
        // hero) goes through `World::equip_character`, which keeps its worn set (DB `0x7DA`) in
        // step with the figure (HERO-01-11).
        let subject = self.inventory_subject(world, hero);
        if matches!(event, CharEvent::Equip { .. } | CharEvent::Unequip { .. })
            && world.character_of(subject).is_some()
        {
            match event {
                CharEvent::Equip { index, slot } => {
                    let item = world
                        .loot
                        .inventory(owner)
                        .and_then(|inv| inv.entries.get(index))
                        .map(|e| e.item);
                    if let (Some(item), true) = (item, self.units.is_some()) {
                        self.pending.push(sf_game::Command::EquipCharacter {
                            subject,
                            slot,
                            item,
                        });
                    }
                }
                CharEvent::Unequip { slot } => {
                    self.pending
                        .push(sf_game::Command::UnequipCharacter { subject, slot });
                }
                _ => {}
            }
            self.touch_windows();
            return;
        }
        let Some(inv) = world.loot.inventory(owner).cloned() else {
            return;
        };
        // The catalogue is read, not taken: the commands below carry the edits, and the
        // sort's tie-break reads the localized names, which stay this window's (MP-01-17).
        let catalog = world.loot.catalog.clone();
        let page_of = |item: u16| {
            catalog
                .as_ref()
                .and_then(|c| c.item(item))
                .map_or(0, |i| i.page())
        };
        match event {
            CharEvent::SortInventory => {
                // The original's sort button (`<>btSort`, command 0x1FC7) sorts the page the
                // item container shows and no other (0x0062A9C0, UI-01-372).
                if let Some(places) = self.sorted_places(world, owner) {
                    self.pending
                        .push(sf_game::Command::SortInventory { owner, places });
                }
            }
            CharEvent::MoveItem { index, slot } => {
                // A bag cell to another: the answer's page is the item's own, and that page's
                // sample plays (`SOUND-01-24`).
                if let Some(page) = inv.entries.get(index).map(|e| page_of(e.item)) {
                    self.page_cue(page);
                }
                self.pending.push(sf_game::Command::MoveInventoryItem {
                    owner,
                    index: u16::try_from(index).unwrap_or(u16::MAX),
                    slot,
                });
            }
            CharEvent::Destroy { index } => {
                // Heard at the sim's answer (`Game::absorb_answers`, 0x00976BD0).
                self.pending.push(sf_game::Command::DestroyItem {
                    owner,
                    index: u16::try_from(index).unwrap_or(u16::MAX),
                });
            }
            CharEvent::Equip { index, slot } => {
                if self.units.is_some() && inv.entries.get(index).is_some() {
                    self.pending.push(sf_game::Command::EquipAvatar {
                        owner,
                        hero,
                        index: u16::try_from(index).unwrap_or(u16::MAX),
                        slot,
                    });
                    self.equip_cue(true);
                }
            }
            CharEvent::Unequip { slot } => {
                if self.units.is_some() {
                    self.pending
                        .push(sf_game::Command::UnequipAvatar { owner, hero, slot });
                    self.equip_cue(false);
                }
            }
            CharEvent::SelectCharacter(_)
            | CharEvent::SpendStat { .. }
            | CharEvent::SpendAbility { .. }
            | CharEvent::LowerStat { .. }
            | CharEvent::LowerAbility { .. }
            | CharEvent::LearnAbility { .. }
            | CharEvent::AutoSetPoints
            | CharEvent::LearnPlan { .. }
            | CharEvent::PlaceRune { .. }
            | CharEvent::TakeRune { .. }
            | CharEvent::UnbindPlace { .. }
            | CharEvent::BoardMessage(_)
            | CharEvent::LearnSpell { .. }
            | CharEvent::Memorise { .. }
            | CharEvent::MoveMemory { .. }
            | CharEvent::Forget { .. } => {}
        }
        self.touch_windows();
    }

    /// The right button released over the inventory window: the direct item action (the
    /// pick-up model's second button - put on, take off, learn, memorise, take back). True
    /// when the window took it.
    pub fn window_right_click(&mut self, world: &World, hero: u16) -> bool {
        if !self.inventory_open {
            return false;
        }
        let Some((x, y)) = self.pointer else {
            return false;
        };
        if !CharWindow::contains(x, y) {
            return false;
        }
        let view = self.char_view(world, hero);
        let event = self
            .window
            .as_mut()
            .and_then(|w| w.right_click(x, y, &view));
        if let Some(event) = event {
            self.apply_char_event(world, hero, event);
        }
        self.touch_windows();
        true
    }

    /// The inventory window and the loot window over a canvas (captures and tests).
    pub(super) fn draw_windows(&self, canvas: &mut Surface, world: &World, hero: u16) {
        if self.inventory_open {
            if let Some(w) = self.window.as_ref() {
                let view = self.char_view(world, hero);
                let mut paint = sf_ui::Paint::canvas(canvas, &self.fonts);
                w.draw_with(&mut paint, &view, &self.quest_data);
            }
        }
        if let (Some(w), true) = (self.window.as_ref(), self.loot_open()) {
            let mut paint = sf_ui::Paint::canvas(canvas, &self.fonts);
            w.draw_loot_with(&mut paint, &self.loot_items(world));
        }
        self.draw_trade_canvas(canvas);
        self.draw_travel(canvas);
    }

    /// Open the inventory window on `page` (the smoke captures).
    pub fn set_window_page(&mut self, page: Page) {
        if let Some(w) = self.window.as_mut() {
            w.set_page(page);
        }
        self.touch_windows();
    }

    /// The quest step the open quest book shows the text of for the pointer, if any.
    pub(super) fn window_hover(&self) -> Option<u32> {
        let win = self.window.as_ref().filter(|_| self.inventory_open)?;
        win.hover_step(&self.quest_data, &self.fonts)
    }

    /// The dressed hero in the equipment page's detail view (200 x 200) or the character info
    /// page's hero frame (267 x 329, round 62), rendered when the page, the size or the worn
    /// items changed. The pictures are rendered on the bust
    /// worker, not here: the first render decodes the model's textures (about a second), and on
    /// the window thread that was the stall every open of the inventory paid (the owner's
    /// round-47 finding). The window opens at once, the pictures arrive a few frames later.
    pub(super) fn ensure_inventory_hero(&mut self, scale: UiScale) {
        if !self.wants_inventory_hero() {
            return;
        }
        let page = self
            .window
            .as_ref()
            .map(|w| w.page())
            .unwrap_or(sf_ui::Page::Equipment);
        // The page's own view: the character info frame is bigger than the detail view, so a
        // page switch asks for its picture again (`inv_asked` holds the size).
        let Some(px) = sf_ui::charwin::hero_pixels_of(page, scale) else {
            return;
        };
        let avatar_px = sf_ui::charwin::hero_avatar_pixels(scale);
        let epoch = self.inv_epoch;
        let want = (epoch, px, avatar_px);
        if self.inv_asked == Some(want) {
            return;
        }
        // A picture of the other page's size would land in this frame cropped: it goes until
        // this page's own arrives.
        if self.inv_pic.as_ref().is_some_and(|(size, _)| *size != px) {
            if let Some(w) = self.window.as_mut() {
                w.set_hero_picture(None);
            }
        }
        let Some((_, bust)) = self.inv_hero.as_ref() else {
            return;
        };
        // The whole figure through the engine's doll camera (UI-01-298); a body the fixed window
        // does not take (no hero wears one) is framed whole.
        if let (Some(bust), Some((_, _, w, h))) =
            (bust.as_ref(), sf_ui::charwin::hero_area_of(page))
        {
            let view = if bust.window_class().hero {
                sf_ui::bust::ENGINE_DOLL
            } else {
                INVENTORY_HERO_VIEW
            };
            self.bust_worker.submit(
                TAG_INV_HERO,
                (epoch, px.0, px.1),
                bust.clone().with_view(w, h),
                px,
                view,
            );
            self.inv_pics_outstanding += 1;
        } else if let Some(w) = self.window.as_mut() {
            w.set_hero_picture(None);
        }
        // The face in each character button at the window's top (equipment and character info):
        // button 0 is the avatar, the rest the rune board's heroes: a summoned one's live
        // figure, a waiting one's record (UI-01-79).
        for i in 0..sf_ui::charwin::CHARACTER_BUTTONS {
            let bust = if i == 0 {
                self.inv_avatar_bust.as_ref()
            } else {
                self.hero_button_busts
                    .get(i - 1)
                    .and_then(Option::as_ref)
                    .or_else(|| self.inv_board_busts.get(i - 1).and_then(Option::as_ref))
            };
            if let Some(bust) = bust {
                self.bust_worker.submit(
                    TAG_INV_FACE + i as u64,
                    (i as u32, epoch, 0),
                    bust.clone(),
                    avatar_px,
                    AVATAR_VIEW,
                );
                self.inv_pics_outstanding += 1;
            }
        }
        let (present, subject) = self.inv_characters;
        if let Some(w) = self.window.as_mut() {
            w.set_characters(present, subject);
        }
        self.inv_face_pics
            .resize_with(sf_ui::charwin::CHARACTER_BUTTONS, || None);
        self.inv_asked = Some(want);
    }
}

/// How much of its height a figure without the engine's fixed window shows in the character
/// window's view: the whole of it with a little air (ours; every hero body takes
/// [`sf_ui::bust::ENGINE_DOLL`]).
pub(super) const INVENTORY_HERO_VIEW: f32 = 1.1;

/// How much of a character's height the inventory's character buttons frame: the head (ours,
/// deviation, unread). The top-bar avatar button no longer uses it: it shows the quick-select
/// face through the portrait atlas's camera (`sf_ui::bust::ENGINE_PORTRAIT`, UI-01-117).
pub(super) const AVATAR_VIEW: f32 = 0.17;

/// The detail views' framing (the selection's detail view, the dialog's two portraits): the
/// engine's fixed camera window (0x00A33120, `sf_ui::bust::ENGINE_WINDOW`).
pub(crate) const DETAIL_VIEW: f32 = sf_ui::bust::ENGINE_WINDOW;

/// The item requirements of chunk 2017 as `(skill, sub-skill, level)` rows by item.
pub fn item_requirements(db: &sf_data::Database) -> BTreeMap<u16, Vec<(u8, u8, u8)>> {
    let mut out: BTreeMap<u16, Vec<(u8, u8, u8)>> = BTreeMap::new();
    if let Some(t) = db.table(2017) {
        for r in t.iter() {
            if let (Some(item), Some(major), Some(minor), Some(level)) = (
                r.u16("ItemID"),
                r.u8("SkillMajorID"),
                r.u8("SkillMinorID"),
                r.u8("SkillLevel"),
            ) {
                out.entry(item).or_default().push((major, minor, level));
            }
        }
    }
    out
}

/// Every item's display name (chunk 2003 through the text chunk), by item id.
pub fn item_names(db: &sf_data::Database) -> BTreeMap<u16, String> {
    let Some(items) = db.table(2003) else {
        return BTreeMap::new();
    };
    // `Database::item_name` scans the item and text tables per call; the whole catalogue is
    // resolved here from two one-pass indexes with the same first-row-wins rule.
    let texts = db.text_map_now();
    let mut first_name: HashMap<u16, Option<u16>> = HashMap::new();
    for r in items.iter() {
        if let Some(id) = r.u16("ItemID") {
            first_name.entry(id).or_insert_with(|| r.u16("NameID"));
        }
    }
    first_name
        .into_iter()
        .filter_map(|(id, name_id)| {
            let text = texts.get(&name_id?)?.clone();
            Some((id, text))
        })
        .collect()
}

/// The spell-scroll placeholders (chunk 2003 `ItemType1` 11, LOOT-01-11): items 2545..2556 and
/// 4590..4597, nameless in the data (their `NameID`s name no string of any language). The
/// engine carries them in a corpse's or chest's loot and replaces each by a real scroll when
/// the loot is taken (0x00627A70 -> CalcScrollDrops 0x006236C0), so a placeholder never
/// reaches the inventory. The UI names them "Spell Scroll" (ours: the game's own scroll names
/// are "Scroll <spell> Level <n>", which only the replacement can know).
pub fn scroll_placeholders(db: &sf_data::Database) -> std::collections::BTreeSet<u16> {
    let Some(items) = db.table(2003) else {
        return Default::default();
    };
    items
        .iter()
        .filter(|r| r.u8("ItemType1") == Some(11))
        .filter_map(|r| r.u16("ItemID"))
        .collect()
}

/// The icon meshes of the hero's command slots: slot i shows the line of the hero's i-th spell
/// (SPELL-01-03). The mesh name is the spell line's UIHandle (chunk 2054) without its
/// extension.
pub fn hero_spell_meshes(
    catalog: &sf_game::spells::SpellCatalog,
    spells: &[u16],
) -> Vec<Option<String>> {
    spells
        .iter()
        .map(|spell| {
            let line = catalog.row(*spell)?.line;
            let handle = catalog.line(line)?.ui_handle.clone();
            let m = handle.trim_end_matches(' ').trim();
            (!m.is_empty()).then(|| m.rsplit_once('.').map_or(m, |(stem, _)| stem).to_string())
        })
        .collect()
}

/// The equipment slots an item may be worn in: the engine's slot table
/// (`ItemCatalog::equip_slot_accepts`, equip command 0x0062AB90: the left hand takes a
/// one-handed weapon, the right refuses a shield). The `equip_slots` stand-in only when the
/// catalogue is absent.
fn engine_wear(
    catalog: Option<&sf_game::loot::LootCatalog>,
    item: u16,
    kind2: Option<u8>,
) -> Vec<u8> {
    match catalog {
        Some(c) => (0..7u8)
            .filter(|slot| c.items.equip_slot_accepts(item, *slot))
            .collect(),
        None => kind2
            .map(sf_game::units::equip_slots)
            .unwrap_or_default()
            .to_vec(),
    }
}
