// SPDX-License-Identifier: GPL-3.0-or-later
//! The quest book: the quest log, the data behind the book and the notices.

use super::*;

/// The quest table's row as the book page needs it (chunk 2061 through the text chunk).
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct QuestMeta {
    pub parent: u32,
    pub main: bool,
    pub title: String,
    pub text: String,
    /// The table's sort order, by which a quest's steps are listed.
    pub sort: u32,
}

/// What the UI remembers of a quest of the script's book.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct QuestSeen {
    pub(super) state: u8,
    pub(super) solved: u16,
    pub(super) order: u32,
}

/// One change of the quest book the UI saw.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct QuestEvent {
    pub tick: u64,
    pub quest: u32,
    pub title: String,
    /// The state before (0 when the quest was new to the book) and after.
    pub from: u8,
    pub to: u8,
}

/// Ticks between two "questbook updated" notices (5 s, the engine's guard: `0x009EDBA0`).
pub(super) const QUEST_NOTICE_GAP: u64 = 50;

impl GameUi {
    /// Give the UI the inventory window with the quest book page, the quest table and the words
    /// of the page (QUEST-01).
    pub fn set_questbook(
        &mut self,
        window: Option<CharWindow>,
        meta: BTreeMap<u32, QuestMeta>,
        texts: QuestTexts,
        notice: Option<String>,
    ) {
        self.window = window;
        self.quest_meta = meta;
        self.quest_texts = texts;
        if let Some(notice) = notice {
            self.quest_notice_text = notice;
        }
        self.touch_windows();
    }

    /// Open the inventory window on its quest book page.
    pub fn open_questbook(&mut self) {
        if let Some(w) = self.window.as_mut() {
            w.set_page(Page::Questbook);
        }
        if !self.inventory_open {
            self.toggle_inventory();
        }
        // The book is a page of the window: the windows' key repaints its rectangle (O5-43).
        self.touch_windows();
    }

    /// Pick a quest on the quest page as a click on its row would (the smoke run's stand-in).
    pub fn choose_quest(&mut self, quest: Option<u32>) {
        if let Some(w) = self.window.as_mut() {
            w.choose(quest);
        }
        self.touch_windows();
    }

    /// Show the active or the solved quests.
    pub fn set_quest_tab(&mut self, tab: sf_ui::Tab) {
        if let Some(w) = self.window.as_mut() {
            w.set_tab(tab);
        }
        self.touch_windows();
    }

    /// The quest changes the UI saw, oldest first.
    pub fn quest_log(&self) -> &[QuestEvent] {
        &self.quest_log
    }

    /// Whether the quest page is on screen.
    pub fn quest_book_shown(&self) -> bool {
        self.inventory_open && self.quest_page() == Some(Page::Questbook)
    }

    /// Where each open quest's next step is (ours, HINTS-01-04); `None` shows no line.
    pub(crate) fn set_quest_maps(
        &mut self,
        maps: Option<std::sync::Arc<sf_ui::quest_maps::QuestMaps>>,
    ) {
        if self.quest_maps != maps {
            self.quest_maps = maps.clone();
            self.quest_data.maps = maps;
            self.touch_windows();
        }
    }

    /// The quest book as the page shows it.
    pub fn questbook(&self) -> &QuestbookData {
        &self.quest_data
    }

    /// The words of the "questbook updated" notice the HUD will post (UI string 0x1B2C).
    pub fn quest_notice_text(&self) -> &str {
        &self.quest_notice_text
    }

    /// The open window's page (for the scenario probes).
    pub fn quest_page(&self) -> Option<Page> {
        self.window.as_ref().map(|w| w.page())
    }

    /// The quest page's tab (for the probes).
    pub fn quest_tab(&self) -> Option<sf_ui::Tab> {
        self.window.as_ref().map(|w| w.tab())
    }

    /// The quest whose detail view is open (for the probes).
    /// A visible line of the quest page: the list's (`detail` false) or the detail column's.
    pub fn quest_row_area(&self, detail: bool, row: usize) -> Option<(i32, i32, u32, u32)> {
        self.window
            .as_ref()?
            .quest_row_area(detail, row, &self.fonts)
    }

    /// Whether the last paint drew the carried item at the window's pointer (`None`: it drew
    /// none).
    pub fn carried_at_pointer(&self) -> Option<bool> {
        let w = self.window.as_ref()?;
        let at = w.carried_drawn_at()?;
        Some(w.state_key().5 == Some(at))
    }

    /// The quest step the pointer is over in the detail column (its text is the hover box).
    pub fn quest_hover_step(&self) -> Option<u32> {
        self.window_hover()
    }

    pub fn quest_chosen(&self) -> Option<u32> {
        self.window.as_ref().and_then(|w| w.chosen())
    }

    /// The item the window's pick-up carries, if it carries one (for the probes, UI-01-102).
    pub fn carried_item(&self, world: &World, hero: u16) -> Option<u16> {
        let view = self.char_view(world, hero);
        self.window.as_ref().and_then(|w| w.carried_item(&view))
    }

    /// The last spell picture drawn on a scroll, relative to its slot `[dx, dy, w, h]` in UI
    /// units (for the probes; UI-01-90's spell layer rectangle, 0x005434B0).
    pub fn scroll_spell_rect(&self) -> Option<[i64; 4]> {
        self.window
            .as_ref()
            .and_then(|w| w.item_art().last_spell_rect())
            .map(|r| {
                [
                    i64::from(r.0),
                    i64::from(r.1),
                    i64::from(r.2),
                    i64::from(r.3),
                ]
            })
    }

    /// The last spell scroll's roll relative to its slot `[dx, dy, w, h]` (for the probes; the
    /// whole slot, stretched per axis - 0x00979560's scale mode 1 for item type 4).
    pub fn scroll_roll_rect(&self) -> Option<[i64; 4]> {
        self.window
            .as_ref()
            .and_then(|w| w.item_art().last_roll_rect())
            .map(|r| {
                [
                    i64::from(r.0),
                    i64::from(r.1),
                    i64::from(r.2),
                    i64::from(r.3),
                ]
            })
    }

    /// The new-ability picker's state and the rows it draws with their canvas areas (for the
    /// probes): `(open, school, spec, rows)`.
    #[allow(clippy::type_complexity)]
    pub fn picker_rows(
        &self,
        view: &sf_ui::charwin::CharView,
    ) -> Option<(
        bool,
        Option<u8>,
        Option<u8>,
        Vec<(String, (i32, i32, u32, u32))>,
    )> {
        self.window.as_ref().map(|w| {
            let (open, school, spec) = w.picker_state();
            (open, school, spec, w.picker_rows(view))
        })
    }

    /// The plans page's board page index (for the probes, the pager arrows).
    pub fn plan_page(&self) -> Option<usize> {
        self.window.as_ref().map(|w| w.plan_page())
    }

    /// The first sync of the quest book, run in the load before the HUD's warm paint
    /// (PERF-01-R27-perf240-1): the same read of the script's rows the first tick makes, whose
    /// baseline (the states the book starts with, no notice, no log entry) normally falls on that
    /// tick. Only for a running game (`tick > 20`): a fresh start's first ticks keep their own
    /// notices. The first real sync is as silent as the original baseline was.
    pub fn warm_quests(&mut self, script: &Option<ScriptApi>, tick: u64) {
        if tick <= 20 {
            return;
        }
        self.sync_quests(script, tick);
        self.quest_warmed = true;
    }

    /// Read the script's quest book: keep the page's data current, log what changed and show the
    /// "questbook updated" notice (message 0x1FC3 -> `0x009EDBA0`: the line is shown when the last
    /// one is at least 5 s old). The first look of a game that starts past its first ticks (a
    /// loaded save) only takes the baseline.
    pub(super) fn sync_quests(&mut self, script: &Option<ScriptApi>, tick: u64) {
        let Some(script) = script.as_ref() else {
            return;
        };
        if !script.is_loaded() {
            return;
        }
        let rows = script.quest_rows();
        let silent = self.quest_warmed || (!self.quest_baseline && tick > 20);
        self.quest_baseline = true;
        self.quest_warmed = false;
        // A quest new to the UI takes the next free place in the order it was first seen (the
        // script layer numbers rows by quest id); a loaded book keeps the order of its rows.
        let mut fresh: Vec<_> = rows
            .iter()
            .filter(|r| !self.quest_seen.contains_key(&r.quest))
            .collect();
        if silent {
            fresh.sort_by_key(|r| (r.order, r.quest));
        } else {
            fresh.sort_by_key(|r| r.quest);
        }
        for r in fresh {
            let order = self.quest_next_order;
            self.quest_next_order += 1;
            self.quest_seen.insert(
                r.quest,
                QuestSeen {
                    state: 0,
                    solved: 0,
                    order,
                },
            );
        }
        let mut changed = false;
        let mut notice = false;
        for r in &rows {
            let state = u8::try_from(r.state).unwrap_or(0);
            let Some(seen) = self.quest_seen.get_mut(&r.quest) else {
                continue;
            };
            if seen.state == state && seen.solved == r.counter {
                continue;
            }
            let from = seen.state;
            seen.state = state;
            seen.solved = r.counter;
            changed = true;
            if !silent {
                let title = self
                    .quest_meta
                    .get(&r.quest)
                    .map_or_else(|| format!("quest {}", r.quest), |m| m.title.clone());
                eprintln!(
                    "spellforce: quest {} \"{title}\": state {from} -> {state}",
                    r.quest
                );
                self.quest_log.push(QuestEvent {
                    tick,
                    quest: r.quest,
                    title,
                    from,
                    to: state,
                });
                notice = true;
            }
        }
        if changed {
            self.rebuild_quest_data();
        }
        if notice
            && self
                .quest_notice_tick
                .is_none_or(|t| tick >= t.saturating_add(QUEST_NOTICE_GAP))
        {
            self.quest_notice_tick = Some(tick);
            let text = self.quest_notice_text.clone();
            // A mod UI's tracker shows this notice as its own update (`UI-MOD-22`).
            self.hud.set_mod_quest_notice(text.clone());
            self.play_sound(sf_sound::UiCue::Interjection);
            self.set_notice(text);
        }
    }

    pub(super) fn rebuild_quest_data(&mut self) {
        // The book holds what the script's book knows; the quest table's remaining rows join
        // as unknown ones (state 0, never solved). They are not dead weight: the lists' query
        // leaves them out of the rows (0x0062D700 / 0x00650E60), but they stay in the tree, so
        // a child of an unknown parent is not promoted to a top-level row
        // (`QuestbookData::top_level`) and a solved step below one is still reached by
        // `QuestbookData::steps`.
        let mut entries: Vec<QuestEntry> = self
            .quest_seen
            .iter()
            .filter(|(_, seen)| seen.state != 0 || seen.solved != 0)
            .map(|(id, seen)| {
                let meta = self
                    .quest_meta
                    .get(id)
                    .cloned()
                    .unwrap_or_else(|| QuestMeta {
                        title: format!("Quest {id}"),
                        ..QuestMeta::default()
                    });
                QuestEntry {
                    id: *id,
                    parent: meta.parent,
                    main: meta.main,
                    title: meta.title,
                    text: meta.text,
                    state: seen.state,
                    solved: seen.solved,
                    order: seen.order,
                    sort: meta.sort,
                }
            })
            .collect();
        let known: std::collections::BTreeSet<u32> = self.quest_seen.keys().copied().collect();
        for (id, meta) in &self.quest_meta {
            if !known.contains(id) {
                entries.push(QuestEntry {
                    id: *id,
                    parent: meta.parent,
                    main: meta.main,
                    title: meta.title.clone(),
                    text: meta.text.clone(),
                    state: 0,
                    solved: 0,
                    order: u32::MAX,
                    sort: meta.sort,
                });
            }
        }
        self.quest_data = QuestbookData::new(entries, self.quest_texts.clone());
        self.quest_data.maps = self.quest_maps.clone();
        for id in &self.quest_deleted {
            self.quest_data.delete(*id);
        }
        // The active quests for a mod UI's quest tracker (`sf_ui::mod_ui`, source `quest.N`):
        // the open ones in the book's order, the first three.
        let open: Vec<String> = self
            .quest_data
            .quests
            .values()
            .filter(|quest| (1..=3).contains(&quest.state))
            .take(3)
            .map(|quest| quest.title.clone())
            .collect();
        self.hud.set_mod_quests(open);
        self.hud
            .set_mod_quest_notice(self.quest_notice_text.clone());
        self.touch_windows();
    }

    /// Delete a quest from the book (`0x1155` "Delete Quest", the trash button on the quest
    /// page; UIG-10). The world keeps its quest: the row (and its steps) are hidden for this
    /// book, and the hidden set survives the script's next book update.
    pub fn delete_quest(&mut self, id: u32) -> bool {
        if !self.quest_data.quests.contains_key(&id) || !self.quest_data.shown(id) {
            return false;
        }
        self.quest_deleted.insert(id);
        self.quest_data.delete(id);
        if let Some(w) = self.window.as_mut() {
            if w.chosen().is_some_and(|q| !self.quest_data.shown(q)) {
                w.choose(None);
            }
        }
        self.touch_windows();
        true
    }

    /// Whether the player deleted any quest from the book (for the probes and the tests).
    pub fn any_quest_deleted(&self) -> bool {
        !self.quest_deleted.is_empty()
    }
}

/// The quest table (chunk 2061) with its texts, by quest id: the parent, the main-quest flag, the
/// title and the long text (`TitleStringID` / `DetailStringID` are keys of the text chunk).
pub fn quest_meta(db: &sf_data::Database, language: u8) -> BTreeMap<u32, QuestMeta> {
    let Some(table) = db.table(2061) else {
        return BTreeMap::new();
    };
    table
        .iter()
        .filter_map(|r| {
            let id = r.u32("QuestID")?;
            let text = |field: &str| {
                r.u16(field)
                    .and_then(|t| db.text(t, language))
                    .unwrap_or_default()
            };
            Some((
                id,
                QuestMeta {
                    parent: r.u32("ParentQuestID").unwrap_or(0),
                    main: r.u8("bMainQuestFlag").unwrap_or(0) != 0,
                    title: text("TitleStringID"),
                    text: text("DetailStringID"),
                    sort: r.u32("SortOrder").unwrap_or(0),
                },
            ))
        })
        .collect()
}
