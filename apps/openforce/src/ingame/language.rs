// SPDX-License-Identifier: GPL-3.0-or-later
//! The text language switched while a game runs (ours, LANG-01): every table the HUD reads its
//! words from is rebuilt in the language the options now say, without a restart. The HUD's
//! captions, the spell tips and the in-game options window follow at once too.

use super::*;

impl GameUi {
    /// Re-read the text the UI shows from `db` in the current text language
    /// ([`sf_data::language::text_language`]): the dialog and subtitle texts, the unit, item and
    /// set names, the quest book, the ability names and the dialog window's words.
    pub fn refresh_language(
        &mut self,
        db: &sf_data::Database,
        strings: &sf_ui::UiStrings,
        spells: Option<&sf_game::spells::SpellCatalog>,
    ) {
        let language = sf_data::language::text_language();
        self.texts = sf_ui::TagTexts::from_database(db, language);
        self.dialog_words = sf_ui::DialogWords::from_strings(strings);
        self.unit_names = unit_names(db, language);
        self.set_texts = set_texts(db, language);
        self.item_names = item_names(db);
        self.scroll_placeholders = crate::ingame::scroll_placeholders(db);
        self.quest_meta = quest_meta(db, language);
        self.quest_texts = QuestTexts::from_strings(strings);
        if let Some(notice) = strings.resolve(0x1B2C) {
            self.quest_notice_text = notice.to_string();
        }
        self.ability_names = AbilityNames::from_database(db, language);
        // The HUD's captions and hints, the in-game options window's labels and the spell tips
        // (the scrolls' tips, from which the command row and the quick bar are listed).
        self.hud.set_strings(strings);
        // Russian and Polish read their own font sheets: load the faces again for the language.
        if let Some(source) = self.font_source.as_ref() {
            if let Some(set) = source(sf_ui::CANVAS_HEIGHT) {
                self.fonts = set;
            }
        }
        self.hud_fonts = None;
        self.set_menu_strings(strings);
        if let Some(catalog) = spells {
            self.item_spell_tips = SpellTipper::new(db, strings, catalog, language).scroll_tips();
        }
        // A language can ship its own pictures: the spell icons are read again.
        self.forget_spell_icons();
        self.hud.forget_small_pictures();
        // The bars read their tips when they are listed: list them again on the next frame.
        self.quick_seen = None;
        self.spell_row_shown = false;
        self.clear_cache();
    }
}
