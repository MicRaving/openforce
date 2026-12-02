// SPDX-License-Identifier: GPL-3.0-or-later
//! Tooltips: the world tip, the figure tip and the spell and item tips.

use super::*;

/// The title of the tooltip the last HUD paint drew (`None`: none), for the scenario probes.
static DRAWN_TIP: std::sync::Mutex<Option<String>> = std::sync::Mutex::new(None);

impl GameUi {
    /// The title of the tooltip last drawn on the HUD picture.
    pub fn drawn_tip_title(&self) -> Option<String> {
        DRAWN_TIP.lock().ok().and_then(|t| t.clone())
    }

    /// The tooltip of what the 3D view shows under the pointer (`None`: nothing); only the
    /// tooltip repaints when it changes.
    pub fn set_world_tip(&mut self, tip: Option<sf_ui::Tip>) {
        self.world_tip = tip;
    }

    /// A copy of the HUD picture without the transient overlays (the hover tooltip, the
    /// notice line and the pointer's marks), for the save/load window's frozen background: a
    /// modal window owns the screen, so none of them may show through it. The overlays are put
    /// back afterwards (the game's next frame repaints them where they differ).
    pub(crate) fn hud_snapshot_clean(
        &mut self,
        viewport: (u32, u32),
        world: &World,
        hero: u16,
    ) -> Option<sf_render::HudLayer> {
        let notice = self.notice.take();
        let tip = self.world_tip.take();
        let pointer = self.pointer.take();
        // The world's cursor (the attack sword, a talk glyph) belongs to the world: a window over
        // it has the arrow, so a software cursor must not be painted into the picture (S-027).
        let cursor = self.cursor_kind.take();
        let _ = self.hud_layer(viewport, world, hero);
        let snapshot = self.hud_snapshot();
        self.notice = notice;
        self.world_tip = tip;
        self.pointer = pointer;
        self.cursor_kind = cursor;
        snapshot
    }

    /// The title of the world tooltip now set (the scenario harness reads it).
    pub fn world_tip_title(&self) -> Option<String> {
        self.world_tip.as_ref().map(|t| t.title.clone())
    }

    /// The body of the world tooltip now set (the scenario harness reads it).
    pub fn world_tip_body(&self) -> Option<String> {
        self.world_tip.as_ref().map(|t| t.body.clone())
    }

    /// The tooltip of a figure of the world: its name and level, life, mana and weapon, then
    /// the description the original gives its unit type (UI-01-44).
    pub fn figure_tip(&self, world: &World, slot: u16, hero: u16) -> Option<sf_ui::Tip> {
        let f = world.figure(slot)?;
        let block = |id: AttributeId| {
            let a = f.stats.get(id);
            (a.current(), i32::from(a.max()))
        };
        let name = if slot == hero && !self.hero_name.is_empty() {
            self.hero_name.clone()
        } else if let Some(title) = Self::hero_title(world, slot) {
            title
        } else {
            self.figure_name(
                f.unit_id,
                f.race,
                world.is_worker(slot),
                slot,
                world.worker_role(slot),
            )
        };
        let state = HudState {
            life: block(AttributeId::Life),
            mana: block(AttributeId::Mana),
            name,
            level: f.level,
            attacks: attacks_of(world, f),
            ..HudState::default()
        };
        let mut tip = self.hud.figure_tip(&state);
        if let Some((_, text)) = sf_ui::tipdata::unit_ext(f.unit_id)
            .and_then(|id| self.ext_text(id))
            .filter(|(_, text)| !text.is_empty())
        {
            tip.body = format!(
                "{}
{text}",
                tip.body
            );
        }
        Some(tip)
    }

    /// The spell tooltips of the scrolls (item id) the spellbook page shows.
    pub fn set_item_spell_tips(&mut self, tips: BTreeMap<u16, sf_ui::Tip>) {
        // The words a tip shows are compared with the drawn one every frame
        // ([`HudCache::tip_content`]): no repaint is dropped for them (O5-43).
        self.item_spell_tips = tips;
    }

    /// The hero tables the rune tooltips read (O3-2).
    pub fn set_rune_catalog(
        &mut self,
        catalog: Option<std::sync::Arc<sf_game::heroes::HeroCatalog>>,
    ) {
        self.rune_catalog = catalog;
        self.clear_cache();
    }

    /// The tooltip of a rune lying in a container (UI-01-135, O3-2 round 2): its name over the
    /// extended text the original sets on an item cell of the rune page (the cell's setter
    /// 0x009BEE50): chunk 2059 id 0x21 when the **avatar** meets the rune's requirements
    /// (0x009BCC30, character 0), else 0x2D. `None` for every other item. Nothing else is
    /// shown: the original gives a rune no stat block.
    pub fn rune_tip(&self, item: u16, usable: bool) -> Option<sf_ui::Tip> {
        let catalog = self.rune_catalog.as_ref()?;
        let rune = catalog.item(item)?;
        if rune.kind != sf_game::heroes::item_type::RUNE {
            return None;
        }
        let ext = if usable {
            sf_ui::tipdata::window::item(sf_ui::Page::Runeboard)?
        } else {
            sf_ui::tipdata::window::RUNE_UNUSABLE
        };
        let body = self.ext_text(ext).map(|(_, body)| body).unwrap_or_default();
        self.rune_with_facts(item, body)
    }

    /// The text of a UI string (chunk 2058) in the game's language.
    pub(super) fn ui_word(&self, id: u16) -> String {
        self.hud
            .strings()
            .resolve(id)
            .map(str::to_string)
            .unwrap_or_default()
    }

    /// A rune's (or its board item's) tooltip as the original builds it (UI-01-135, the builder
    /// 0x009D5B90): `<name> <Level>: n`, the summon time, and for a hero its abilities,
    /// attributes, resistances and speeds, each line a gold label over white values; `general`
    /// is the green text under them. A worker rune shows the name, the level and the time.
    fn rune_with_facts(&self, item: u16, general: String) -> Option<sf_ui::Tip> {
        use sf_ui::tooltip::Fact;
        let catalog = self.rune_catalog.as_ref()?;
        let rune = catalog.item(item)?;
        let creature = catalog.creatures.get(&rune.creo)?;
        // The name is the hero's: a rune is named "Rune <hero>", the board item it becomes "<hero>".
        let name = self.item_name(catalog.board_item_of(item).unwrap_or(item));
        let label = |id: u16| format!("{}:", self.ui_word(id));
        let signed = |v: u16| {
            let v = v as i16;
            (v != 0).then(|| {
                if v > 0 {
                    format!("+{v}")
                } else {
                    v.to_string()
                }
            })
        };
        let list = |names: &[u16], values: &[u16], sep: &str, suffix: &str| -> String {
            names
                .iter()
                .zip(values)
                .filter_map(|(n, v)| Some(format!("{} {}{suffix}", self.ui_word(*n), signed(*v)?)))
                .collect::<Vec<_>>()
                .join(sep)
        };
        let mut facts = vec![Fact {
            label: label(0x11c2),
            value: format!("{:.1}", f64::from(creature.cast_ms) / 1000.0),
            grey: true,
        }];
        // Only the ability block is the hero's (the record's id is non-zero, 0x009D5B90); the
        // attribute, resistance and speed lines are built for every creature and shown when the
        // record has a non-zero value.
        let abilities: Vec<String> = if rune.is_hero() {
            creature
                .abilities
                .iter()
                .filter(|a| a[0] != 0xFF)
                .map(|a| format!("{} {}", self.ability_names.get(a[0], a[1]), a[2]))
                .collect()
        } else {
            Vec::new()
        };
        let b = &creature.bases;
        let pick = |ix: &[usize]| -> Vec<u16> {
            ix.iter().map(|i| b.get(*i).copied().unwrap_or(0)).collect()
        };
        // The short twin (0x009D77F0): with the extended tooltips switched off the engine shows
        // the name, the requirement line and the casting time only - no ability, attribute,
        // resistance or speed block. It is chosen by the flag argument of
        // `CUiMain::SetExtendedTooltip`'s unit case (0x009F4C20), the same "extended" that the
        // `UserInterface.ExtendedTooltips` row switches (UI-01-135, UIG-06).
        let extended = self.hud.strings().extended_tooltips();
        let sections = if extended {
            [
                (0x11c6, format!(" {}", abilities.join(",  "))),
                (
                    0x112a,
                    list(
                        &[0x112f, 0x1132, 0x1130, 0x1131, 0x112e, 0x112d, 0x1133],
                        &pick(&[0, 1, 3, 2, 6, 5, 4]),
                        ", ",
                        "",
                    ),
                ),
                (
                    0x11bd,
                    list(
                        &[0x11be, 0x11bf, 0x11c0, 0x11c1],
                        &pick(&[7, 8, 9, 10]),
                        ", ",
                        "",
                    ),
                ),
                (
                    0x1134,
                    list(&[0x118c, 0x118d, 0x118e], &pick(&[11, 12, 13]), " ", "%"),
                ),
            ]
        } else {
            [
                (0x11c6, String::new()),
                (0x112a, String::new()),
                (0x11bd, String::new()),
                (0x1134, String::new()),
            ]
        };
        for (id, value) in sections {
            if !value.trim().is_empty() {
                facts.push(Fact {
                    label: label(id),
                    value,
                    grey: false,
                });
            }
        }
        Some(
            sf_ui::Tip::new(format!("{name} {}", label(0x1149)), general)
                .with_facts(creature.level.to_string(), facts),
        )
    }

    /// Whether the avatar of `owner` meets a rune's requirements: the original checks character 0
    /// for the rune page (0x009BEE50 -> 0x009BCC30), whoever's window is open.
    ///
    /// **Ours (round 26, orders26):** a hero rune whose creature already sits on one of the
    /// player's hero places is refused by the board's drop (`0x00649000`, HERO-01-19 point 3), so
    /// the page's cell text says it cannot be inserted (`0x2D`) instead of promising it (`0x21`).
    /// `0x009BEE50` tests only the requirements; the drop's own guard is the refusal this tip
    /// answers, so the words are the engine's and the state is ours.
    pub(super) fn rune_usable(&self, world: &World, owner: u16, item: u16) -> bool {
        let level = world
            .avatar_of(owner)
            .and_then(|a| world.figure(a))
            .map_or(1, |f| f.level);
        let slots = world.xp.abilities(owner).unwrap_or(&self.abilities);
        if !self.can_use(item, level, slots) {
            return false;
        }
        let Some(catalog) = self.rune_catalog.as_ref() else {
            return true;
        };
        let Some(rune) = catalog.item(item) else {
            return true;
        };
        if !rune.is_hero() {
            return true;
        }
        !world.hero_creature_on_board(owner, rune.creo)
    }

    /// The tips of the runes that sit on the board, by board item (the places' setters, hero
    /// 0x009C2C60 and worker 0x009C3410): a hero place says 0x23, or 0x2E once the hero is
    /// summoned; a worker place says 0x24 (its "activated" state 0x2C is not decoded: the
    /// original reads it from the place's own state word, so the tip stays 0x24).
    pub(super) fn board_rune_tips(
        &self,
        board: &sf_ui::charwin::RuneBoardView,
    ) -> BTreeMap<u16, sf_ui::Tip> {
        use sf_ui::tipdata::window as w;
        let tip = |item: u16, ext: u16| {
            let body = self.ext_text(ext).map(|(_, b)| b).unwrap_or_default();
            Some((item, self.rune_with_facts(item, body)?))
        };
        let heroes = board
            .heroes
            .iter()
            .enumerate()
            .filter(|(_, item)| **item != 0)
            .filter_map(|(i, item)| {
                let active = board.summoned.get(i).copied().unwrap_or(false);
                tip(
                    *item,
                    if active {
                        w::RUNE_HERO_ACTIVE
                    } else {
                        w::RUNE_HERO_PLACED
                    },
                )
            });
        let workers = board
            .workers
            .iter()
            .filter(|item| **item != 0)
            .filter_map(|item| tip(*item, w::RUNE_WORKER_PLACED));
        heroes.chain(workers).collect()
    }
    /// The items that have a name, by id, with the name the inventory shows (the dev menu's
    /// item list).
    pub fn named_items(&self) -> Vec<(u16, String)> {
        self.item_names
            .iter()
            .map(|(id, name)| (*id, name.clone()))
            .collect()
    }

    /// The spell scrolls by item id, with the name of the spell they teach (the spellbook's
    /// tooltip title; the dev menu's spell list).
    pub fn spell_item_names(&self) -> Vec<(u16, String)> {
        self.item_spell_tips
            .iter()
            .map(|(id, tip)| (*id, tip.title.clone()))
            .collect()
    }

    /// The `ExtendedTooltips` option (`UI-01-44`): off shows only the short hints, so every
    /// extended body reads empty.
    pub fn set_extended_tooltips(&mut self, on: bool) {
        // What the tip says is compared with the drawn one every frame: the tip's box repaints
        // when the words change under a still pointer (O5-43).
        self.hud.set_extended_tooltips(on);
    }

    /// The extended tooltip `id` (chunk 2059) as header and body text, for the tooltips the app
    /// builds around game data.
    pub fn ext_text(&self, id: u16) -> Option<(String, String)> {
        self.hud
            .strings()
            .ext_tooltip(id)
            .map(|(h, b)| (h.to_string(), b.to_string()))
    }

    /// The tooltip of what is under the pointer, over everything else (UI-01-44): an item or spell
    /// of the open window, else the HUD control or the minimap. Returns the box it took.
    pub(super) fn draw_tooltip(
        &self,
        surface: &mut Surface,
        fonts: &FontSet,
        scale: UiScale,
        ctx: &PaintCtx<'_>,
    ) -> Option<Rect> {
        let at = self.pointer?;
        let tip = self.current_tip(ctx);
        if let Ok(mut last) = DRAWN_TIP.lock() {
            *last = tip.as_ref().map(|t| t.title.clone());
        }
        sf_ui::tooltip::draw(surface, fonts, scale, &tip?, at)
    }

    /// What the tooltip says now (`None`: no tooltip): an item, spell or control of the open
    /// window, the loot window, an RTS command, a HUD control, bar or resource, the minimap, or
    /// the figure or building the 3D view has under the pointer.
    pub(super) fn current_tip(&self, ctx: &PaintCtx<'_>) -> Option<sf_ui::Tip> {
        let (state, char_view) = (ctx.state, ctx.char_view);
        let at = self.pointer?;
        if self.hud.dialog_mode() || self.menu_open() {
            return None;
        }
        if self.trade_contains_pointer() {
            return self.trade_tip();
        }
        if let (true, Some(win), Some(view)) =
            (self.inventory_open, self.window.as_ref(), char_view)
        {
            if CharWindow::contains(at.0, at.1) {
                // A step row of the quest book's detail column carries its hint: the step's
                // title in the hint colour 0x120 over its long text in 0x11B (0x009C7750 builds
                // "title \n text" and sets it as the row's hint, which the screen's hint label
                // shows at the pointer like every other control's; UI-01-108).
                if let Some(entry) = self
                    .window_hover()
                    .and_then(|step| self.quest_data.quests.get(&step))
                {
                    return Some(sf_ui::Tip::new(entry.title.clone(), entry.text.clone()));
                }
                return win.hover_tip(view);
            }
        }
        if let (Some(win), true) = (self.window.as_ref(), self.loot_open()) {
            if CharWindow::loot_click(at.0, at.1, 0).is_some() {
                return win.loot_tip(
                    at,
                    ctx.loot,
                    &|i| self.item_name(i),
                    &|i| self.item_stats(i),
                    &|i| self.rune_tip(i, true).or_else(|| self.plan_tip(i)),
                );
            }
        }
        if let Some(i) = self.portrait_under_pointer() {
            return self.portrait_tip(i, state);
        }
        if let Some(button) = self
            .rts_view
            .hit(at.0, at.1)
            .and_then(|i| self.rts_view.buttons.get(i))
        {
            let body = button
                .ext
                .and_then(|id| self.ext_text(id))
                .map(|(h, b)| if h.is_empty() { b } else { format!("{h}\n{b}") })
                .unwrap_or_default();
            return Some(
                sf_ui::Tip::new(button.tip.clone(), body).with_alerts(button.alerts.clone()),
            );
        }
        if let Some(tip) = self.hud.hover_tip(at, state) {
            return Some(tip);
        }
        if self.hud.blocks_pointer(at.0, at.1) {
            return None;
        }
        self.world_tip.clone()
    }
}

/// What a spell tooltip is made of: the description of each spell line (chunk 2054
/// `DescriptionID`, record offset 73), the install's words and the spell data.
pub struct SpellTipper<'a> {
    pub(super) db: &'a sf_data::Database,
    pub(super) strings: &'a sf_ui::UiStrings,
    pub(super) catalog: &'a sf_game::spells::SpellCatalog,
    pub(super) language: u8,
    pub(super) words: sf_ui::spelltip::SpellWords,
    /// Line id -> its description's UI string id.
    pub(super) desc: HashMap<u16, u16>,
}

impl<'a> SpellTipper<'a> {
    pub fn new(
        db: &'a sf_data::Database,
        strings: &'a sf_ui::UiStrings,
        catalog: &'a sf_game::spells::SpellCatalog,
        language: u8,
    ) -> Self {
        let mut desc: HashMap<u16, u16> = HashMap::new();
        if let Some(lines) = db.table(2054) {
            for r in lines.iter() {
                let b = r.bytes();
                if let (Some(id), Some(lo), Some(hi)) = (r.u16("SpellLineID"), b.get(73), b.get(74))
                {
                    desc.insert(id, u16::from_le_bytes([*lo, *hi]));
                }
            }
        }
        Self {
            db,
            strings,
            catalog,
            language,
            words: sf_ui::spelltip::SpellWords::from_strings(strings),
            desc,
        }
    }

    /// The tooltip of spell `spell` in the layout of the original (`UI-01-44`, `spelltip`): the
    /// line's name and the spell's level (the highest level of its requirements), mana usage,
    /// casting and recast time, range and the description with the spell's values.
    pub fn tip(&self, spell: u16) -> Option<sf_ui::Tip> {
        let row = self.catalog.row(spell)?;
        let line = self.catalog.line(row.line)?;
        let description = self
            .desc
            .get(&row.line)
            .and_then(|d| self.strings.resolve(*d))
            .unwrap_or_default()
            .to_string();
        // A leading `#SPELLREF(k)` names the parameter that holds the base spell's id: the
        // referenced line's text is appended with the referenced spell's own parameters
        // (0x009D7C20, UI-01-44 / UIG-12).
        let reference = sf_ui::spelltip::reference_index(&description)
            .and_then(|k| row.params.get(k).copied())
            .and_then(|id| u16::try_from(id).ok())
            .and_then(|id| {
                let r = self.catalog.row(id)?;
                Some(sf_ui::spelltip::SpellReferenced {
                    name: self
                        .db
                        .text(self.catalog.line(r.line)?.text_id, self.language)
                        .unwrap_or_default(),
                    description: self
                        .desc
                        .get(&r.line)
                        .and_then(|d| self.strings.resolve(*d))
                        .unwrap_or_default()
                        .to_string(),
                    params: r.params,
                })
            });
        let facts = sf_ui::spelltip::SpellFacts {
            name: self
                .db
                .text(line.text_id, self.language)
                .unwrap_or_default(),
            level: row.requirements.iter().map(|r| r[2]).max().unwrap_or(0),
            mana: row.mana,
            cast_ms: row.cast_ms,
            recast_ms: row.recast_ms,
            min_range: row.min_range,
            max_range: row.max_range,
            description,
            params: row.params,
        };
        Some(sf_ui::spelltip::spell_tip_with(
            &self.words,
            &facts,
            reference.as_ref(),
        ))
    }

    /// The tooltips of the spell items of the install, by item id (the spellbook page and the
    /// backpack): a scroll shows the tooltip of its spell (SPELL-01-25), so the scrolls of chunk
    /// 2013 are walked beside the installed items of chunk 2018.
    pub fn scroll_tips(&self) -> BTreeMap<u16, sf_ui::Tip> {
        self.catalog
            .spell_items()
            .filter_map(|(item, spell)| Some((item, self.tip(spell)?)))
            .collect()
    }
}

/// The tooltips of the spell bar, slot by slot (UI-01-44, [`SpellTipper::tip`]).
pub fn spell_tips(
    db: &sf_data::Database,
    strings: &sf_ui::UiStrings,
    catalog: &sf_game::spells::SpellCatalog,
    spells: &[u16],
    language: u8,
) -> Vec<Option<sf_ui::Tip>> {
    let tipper = SpellTipper::new(db, strings, catalog, language);
    spells.iter().map(|spell| tipper.tip(*spell)).collect()
}
