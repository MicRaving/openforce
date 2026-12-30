// SPDX-License-Identifier: GPL-3.0-or-later
//! Tooltips: the world tip, the figure tip and the spell and item tips.

use sf_ui::hud::TipFacts;

use super::*;

/// The tooltip the last HUD paint drew (`None`: none), for the scenario probes.
static DRAWN_TIP: std::sync::Mutex<Option<sf_ui::Tip>> = std::sync::Mutex::new(None);

/// `ItemType2` of a two-handed weapon: the item tooltip's name carries `(2H)` (0x009D1D30).
pub(super) const TWO_HANDED: u8 = 8;
/// The item type of a robe, which covers the legs' slot (chunk 2003 `ItemType2`, 0x009BD9B0).
pub(super) const ROBE: u8 = 10;

/// The character an item tooltip is read for: what the requirement rows, the class gate and the
/// numbers of his blows need (0x009D1D30, 0x009BCC30).
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(super) struct ItemUser {
    pub(super) level: u8,
    pub(super) slots: Vec<[u8; 3]>,
    pub(super) strength: u16,
    pub(super) dexterity: u16,
    pub(super) intelligence: u16,
    /// The `EquipMode` of the character's creature; 1 for the avatar.
    pub(super) equip_mode: u8,
}

impl ItemUser {
    pub(super) fn of_figure(f: &sf_game::Figure, slots: Vec<[u8; 3]>, equip_mode: u8) -> ItemUser {
        ItemUser {
            level: f.level,
            slots,
            strength: f.stats.strength.max(),
            dexterity: f.stats.dexterity.max(),
            intelligence: f.stats.intelligence.max(),
            equip_mode,
        }
    }

    /// What a blow of `raw` weapon damage deals before the target's armour: `raw * 3 * strength *
    /// (level + 9) / 1000`, rounded (0x00717050; the number `World::weapon_rows` shows too).
    pub(super) fn damage(&self, raw: u16) -> i32 {
        i32::from(sf_game::combat::physical_damage(
            self.strength,
            self.level,
            raw,
            0,
            sf_game::combat::DamageModifiers {
                sharpness: 100,
                blunt: 100,
                slash: 100,
            },
            false,
        ))
    }
}

/// How much the tooltip of figure `slot` tells the player of `hero` (0x00A47A70, UI-01-373).
pub(super) fn tip_facts(world: &World, slot: u16, hero: u16) -> TipFacts {
    match (world.figure(hero), world.figure(slot)) {
        (Some(h), Some(f)) if h.owner != f.owner => {
            if crate::looting::is_hostile(world, h, f) {
                TipFacts::Hostile
            } else {
                TipFacts::NameOnly
            }
        }
        _ => TipFacts::Own,
    }
}

/// One effect spell of an item: its line, the line's name and what it does.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct EffectText {
    pub line: u16,
    pub name: String,
    pub text: String,
}

/// The words of the spell effects the item and figure tooltips list (0x009D1D30, 0x009D0070).
#[derive(Clone, Debug, Default)]
pub struct EffectTexts {
    /// The effects of the items of chunk 2014 whose line has a description.
    pub items: BTreeMap<u16, Vec<EffectText>>,
    /// Spell line -> its name and its description's template; lines without a description are
    /// left out, as the original skips them.
    pub lines: BTreeMap<u16, (String, String)>,
}

impl GameUi {
    /// The title of the tooltip last drawn on the HUD picture.
    pub fn drawn_tip_title(&self) -> Option<String> {
        DRAWN_TIP
            .lock()
            .ok()
            .and_then(|t| t.as_ref().map(|t| t.title.clone()))
    }

    /// What the tooltip last drawn says, a line each, with what it prints red in `[red ...]`.
    pub fn drawn_tip_lines(&self) -> Option<Vec<String>> {
        let tip = DRAWN_TIP.lock().ok()?.clone()?;
        let red = |text: &str, red: bool| {
            if red {
                format!("[red {}]", text.trim())
            } else {
                text.trim().to_string()
            }
        };
        let fact = |f: &sf_ui::tooltip::Fact| {
            let mut words = vec![f.label.trim().to_string()];
            if f.runs.is_empty() {
                words.push(red(&f.value, f.red));
            } else {
                words.extend(f.runs.iter().map(|(t, r)| red(t, *r)));
            }
            words.retain(|w| !w.is_empty());
            words.join(" ")
        };
        let mut out = vec![format!("{} {}", tip.title, tip.head_value)
            .trim()
            .to_string()];
        out.extend(tip.facts.iter().map(fact));
        out.extend(tip.body.lines().map(str::to_string));
        out.extend(tip.alerts.iter().map(|a| red(a, true)));
        out.extend(tip.rows.iter().map(|r| match &r.line {
            Some(line) => fact(line),
            None => format!("{} {}", r.label, r.value),
        }));
        Some(out)
    }

    /// The tooltip of what the 3D view shows under the pointer (`None`: nothing); only the
    /// tooltip repaints when it changes.
    pub fn set_world_tip(&mut self, tip: Option<sf_ui::Tip>) {
        self.world_tip = tip;
    }

    /// What the worker command's tooltip says about the wait (ours, HINTS-01): `None` without
    /// the extra hints or an own monument.
    pub fn set_worker_wait(&mut self, wait: Option<sf_game::rts::hints::WorkerWait>) {
        self.worker_wait = wait;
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

    /// Whether the drawn box beside the pointer lies on the name over the pointed thing (the
    /// scenario harness reads it; `None`: no box, or no name).
    pub fn world_tip_on_name(&self) -> Option<bool> {
        let name = self.world_tip.as_ref()?.keep_clear?;
        let tip = self.cache.as_ref()?.tip?;
        Some(super::hud_minimap::overlaps(tip, name))
    }

    /// The body of the world tooltip now set (the scenario harness reads it).
    pub fn world_tip_body(&self) -> Option<String> {
        self.world_tip.as_ref().map(|t| t.body.clone())
    }

    /// What a figure of the world is called (0x006FDECB): the title of its tooltip and the name
    /// over it under the pointer.
    pub fn name_of_figure(&self, world: &World, slot: u16, hero: u16) -> Option<String> {
        let f = world.figure(slot)?;
        if slot == hero && !self.hero_name.is_empty() {
            return Some(self.hero_name.clone());
        }
        Some(self.given_name(world, slot, hero).unwrap_or_else(|| {
            self.figure_name(
                f.unit_id,
                f.race,
                world.is_worker(slot),
                slot,
                world.worker_role(slot),
            )
        }))
    }

    /// The tooltip of a figure of the world: its name and level, life, mana and weapon, then
    /// the description the original gives its unit type (UI-01-44).
    pub fn figure_tip(&self, world: &World, slot: u16, hero: u16) -> Option<sf_ui::Tip> {
        let f = world.figure(slot)?;
        let block = |id: AttributeId| {
            let a = f.stats.get(id);
            (a.current(), i32::from(a.max()))
        };
        let name = self.name_of_figure(world, slot, hero)?;
        let tip_facts = tip_facts(world, slot, hero);
        let state = HudState {
            tip_facts,
            life: block(AttributeId::Life),
            mana: block(AttributeId::Mana),
            name,
            level: f.level,
            attacks: attacks_of(world, f),
            ..HudState::default()
        };
        let mut tip = self.hud.figure_tip(&state);
        for line in self.figure_effects(world, slot, hero) {
            tip.body.push('\n');
            tip.body.push_str(&line);
        }
        if let Some((_, text)) = sf_ui::tipdata::unit_ext(f.unit_id)
            .and_then(|id| self.ext_text(id))
            .filter(|(_, text)| !text.is_empty() && tip_facts != TipFacts::NameOnly)
        {
            tip.body = format!(
                "{}
{text}",
                tip.body
            );
        }
        Some(tip)
    }

    /// The words of the spell effects the item and figure tooltips list.
    pub fn set_effect_texts(&mut self, texts: EffectTexts) {
        self.effect_texts = texts;
        self.touch_windows();
    }

    /// The effect lines of a figure's tooltip (0x009D0070): each effect of its worn weapons with
    /// the chance a blow sets it off, then "Spells:" over every spell that runs on it, a name and
    /// its description each. Line 0xF1 alone does not open the list. A friend's or a neutral
    /// figure's say none ([`TipFacts::NameOnly`], 0x00A47A70).
    pub(super) fn figure_effects(&self, world: &World, slot: u16, hero: u16) -> Vec<String> {
        let Some(f) = world.figure(slot) else {
            return Vec::new();
        };
        if tip_facts(world, slot, hero) == TipFacts::NameOnly {
            return Vec::new();
        }
        let effect = self.ui_word(0x1996);
        let mut out = Vec::new();
        for at in [1usize, 3] {
            let item = f.equipment.get(at).copied().unwrap_or(0);
            for e in self.effect_texts.items.get(&item).into_iter().flatten() {
                let chance = sf_game::combat::enchant_chance(
                    f.stats.dexterity.max(),
                    f.stats.intelligence.max(),
                    e.line,
                );
                out.push(format!(
                    "{effect}: {} ({}.{}%)",
                    e.name,
                    chance / 100,
                    chance % 100 / 10
                ));
                out.push(e.text.clone());
            }
        }
        let table = &world.handlers.spell_table;
        let running: Vec<&sf_game::spells::SpellSlot> = table
            .on_figure(slot)
            .iter()
            .filter_map(|i| table.get(*i))
            .take(15)
            .collect();
        if running.iter().any(|s| s.line != 0xF1) {
            let lines: Vec<String> = running
                .iter()
                .filter_map(|s| {
                    let (name, text) = self.effect_texts.lines.get(&s.line)?;
                    let params = world.handlers.spells.row(s.spell)?.params;
                    Some([name.clone(), sf_ui::spelltip::fill(text, &params)])
                })
                .flatten()
                .collect();
            if !lines.is_empty() {
                out.push(format!("{}:", self.ui_word(0x12c2)));
                out.extend(lines);
            }
        }
        out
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

    /// A rune's (or its board item's) tooltip as the original builds it (UI-01-135): the name with
    /// the level, the conditions if the item asks any, the summon time; a creature of no race - in
    /// the data every hero - then has its abilities, attributes, resistances and speeds
    /// (0x009D5B90), each line a gold label over white values, and any other - every worker - has
    /// nothing more (0x009D77F0). The switch is the creature row's race (record byte `+0xDB`,
    /// copied by 0x0062D900 out of chunk 2005), not the `ExtendedTooltips` option. `general` is
    /// the green text under them.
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
        let mut asks = ItemStats::default();
        self.ask_conditions(item, None, &mut asks);
        let mut facts: Vec<Fact> = self
            .window
            .as_ref()
            .and_then(|w| sf_ui::itemtip::conditions(&asks, &w.tip_words()))
            .into_iter()
            .collect();
        facts.push(Fact::grey(
            label(0x11c2),
            format!("{:.1}", f64::from(creature.cast_ms) / 1000.0),
        ));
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
        let sections = if creature.race == 0 {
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
            Default::default()
        };
        for (id, value) in sections {
            if !value.trim().is_empty() {
                facts.push(Fact::gold(label(id), value));
            }
        }
        Some(
            sf_ui::Tip::new(format!("{name} {}", label(0x1149)), general)
                .with_facts(creature.level.to_string(), facts),
        )
    }

    /// The avatar of `owner` as an item's user.
    pub(super) fn avatar_user(&self, world: &World, owner: u16) -> ItemUser {
        let slots = world
            .xp
            .abilities(owner)
            .unwrap_or(&self.abilities)
            .to_vec();
        match world.avatar_of(owner).and_then(|a| world.figure(a)) {
            Some(f) => ItemUser::of_figure(f, slots, 1),
            None => ItemUser {
                level: 1,
                slots,
                equip_mode: 1,
                ..ItemUser::default()
            },
        }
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
        let user = self.avatar_user(world, owner);
        if !self.can_use(item, &user) {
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
    /// summoned; a worker place says 0x24, or 0x2C once a monument holds its place (the place's
    /// content tag 2, 0x009C09D0; UI-01-332).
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
        // A worker place is "activated" (content tag 2, written by 0x009C09D0 on UI message
        // 0x10, whose byte is the place code) once a monument holds its place code: the board's
        // `held` (`World::places_holding`, the same `category*16 + index + 1` packing).
        let workers = board
            .workers
            .iter()
            .enumerate()
            .filter(|(_, item)| **item != 0)
            .filter_map(|(i, item)| {
                let active = board.held.get(i).copied().unwrap_or(false);
                tip(
                    *item,
                    if active {
                        w::RUNE_WORKER_ACTIVE
                    } else {
                        w::RUNE_WORKER_PLACED
                    },
                )
            });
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

    /// The extended tooltips whose text stands in `text` ([`UiStrings::ext_ids_in`]).
    ///
    /// [`UiStrings::ext_ids_in`]: sf_ui::text::UiStrings::ext_ids_in
    pub fn ext_ids_in(&self, text: &str) -> Vec<u16> {
        self.hud.strings().ext_ids_in(text)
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
            *last = tip.clone();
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
                // A quest row of the quest book, in the list as in the detail column, carries its
                // hint: the title in the hint colour 0x120 over the long text in 0x11B (0x009C7BD0
                // and 0x009C7750 build "title \n text" and set it as the row's hint, which the screen's hint label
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
                let user = ctx
                    .world
                    .and_then(|w| Some(self.avatar_user(w, w.figure(ctx.hero)?.owner)));
                return win.loot_tip(
                    at,
                    ctx.loot,
                    &|i| self.item_name(i),
                    &|i| match &user {
                        Some(u) => self.item_stats_for(i, u),
                        None => self.item_stats(i, None),
                    },
                    &|i| {
                        self.rune_tip(i, true)
                            .or_else(|| ctx.world.and_then(|w| self.plan_tip(w, ctx.hero, i)))
                    },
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
            // "The unit limit will increase to %i units. The upgrade costs %i food." (0x119,
            // 0x00A46AC0), filled with the level the button buys.
            let body = match button.action {
                sf_ui::rtspanel::RtsAction::ArmyLevel { level, .. } => {
                    use sf_game::rts::monument::{ARMY_CAP, ARMY_LEVEL_FOOD};
                    let of = |t: &[u16]| t.get(usize::from(level)).copied().unwrap_or(0);
                    body.replacen("%i", &of(&ARMY_CAP).to_string(), 1).replacen(
                        "%i",
                        &of(&ARMY_LEVEL_FOOD).to_string(),
                        1,
                    )
                }
                _ => body,
            };
            let (title, head, facts) = ctx
                .world
                .and_then(|w| self.command_facts(w, ctx.hero, button))
                .unwrap_or_else(|| (button.tip.clone(), String::new(), Vec::new()));
            // A disabled button's alert that repeats the extended body (a bindstone out of reach:
            // row 0x114 is both) is not printed twice; the body carries the words.
            let body_trim = body.trim();
            let alerts: Vec<String> = button
                .alerts
                .iter()
                .filter(|a| a.trim() != body_trim)
                .cloned()
                .collect();
            return Some(
                sf_ui::Tip::new(title, body)
                    .with_facts(head, facts)
                    .with_alerts(alerts),
            );
        }
        // The monument window's parts and a bindstone's detail view (0x00A4AEE0, UI-01-362).
        if let Some(id) = self.rts_view.part_tip(at.0, at.1) {
            return self
                .ext_text(id)
                .map(|(title, body)| sf_ui::Tip::new(title, body))
                .filter(|t| !t.is_empty());
        }
        if let Some(mut tip) = self.hud.hover_tip(at, state) {
            // The detail view's own tooltip is the figure's (0x00A47A70 -> 0x009D0070): its
            // effects follow the weapons. The avatar's symbol shows the same lines under its
            // own text.
            let figure = self.hud.figure_tip(state);
            let shows_figure = tip.title == figure.title && tip.body.ends_with(&figure.body);
            if let Some(world) = ctx.world.filter(|_| shows_figure) {
                let slot = self.selected_other(world, ctx.hero).unwrap_or(ctx.hero);
                for line in self.figure_effects(world, slot, ctx.hero) {
                    tip.body.push('\n');
                    tip.body.push_str(&line);
                }
            }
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

    /// The names and descriptions of the spell lines, and every item's effects (chunk 2014, the
    /// walk of 0x009D1D30: the list ends at the first empty word).
    pub fn effect_texts(&self) -> EffectTexts {
        let mut out = EffectTexts::default();
        for (line, d) in &self.desc {
            let Some(text) = self.strings.resolve(*d).filter(|t| !t.is_empty()) else {
                continue;
            };
            let name = self
                .catalog
                .line(*line)
                .and_then(|l| self.db.text(l.text_id, self.language))
                .unwrap_or_default();
            out.lines.insert(*line, (name, text.to_string()));
        }
        for (item, spells) in self.catalog.effect_items() {
            let effects: Vec<EffectText> = spells
                .iter()
                .take_while(|s| **s != 0)
                .filter_map(|s| {
                    let row = self.catalog.row(*s)?;
                    let (name, text) = out.lines.get(&row.line)?;
                    Some(EffectText {
                        line: row.line,
                        name: name.clone(),
                        text: sf_ui::spelltip::fill(text, &row.params),
                    })
                })
                .collect();
            if !effects.is_empty() {
                out.items.insert(item, effects);
            }
        }
        out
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
