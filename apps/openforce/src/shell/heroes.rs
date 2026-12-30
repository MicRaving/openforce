// SPDX-License-Identifier: GPL-3.0-or-later
//! The campaign screen's saved heroes: the arrows, the name, the hero's own save list, the
//! 3-D preview and Delete Character (`CUiMenuPreLoad`, `docs/spec/UI-01.md` UI-01-90).
//!
//! The engine keeps a list of hero names (one 16-byte string each, `+0x7AC`) and a selected index
//! (`+0x3F4`); the arrows' callback (`0x00A06500`) copies the navigator's index into it and
//! rebuilds the save list of that hero (`0x00A04950`). OpenForce's heroes are the players its
//! saves name (`<player>~<label>.sav`, else the folder the save lies in).

use super::*;

/// The saved heroes and the one shown.
#[derive(Default)]
pub(super) struct Heroes {
    /// Every row of the save folders (newest first), whatever hero it belongs to.
    rows: Vec<sf_ui::SaveRow>,
    /// The hero names, sorted (the arrows walk this list).
    names: Vec<String>,
    index: usize,
    /// The screen's name field, arrows and list follow the state (set on any change).
    pub(super) dirty: bool,
    /// The player has walked the arrows since the last game started: the hero shown is then the
    /// player's own pick and outranks the hero played last (r70).
    pub(super) touched: bool,
}

impl Heroes {
    /// The heroes of `rows`, with `first` selected when a hero of that name is in the list, else
    /// `then`, else the first hero (names compare as the save files' names do: a hero that was
    /// deleted or is unknown leaves the first one shown).
    pub(super) fn from_rows(
        rows: Vec<sf_ui::SaveRow>,
        first: Option<&str>,
        then: Option<&str>,
    ) -> Self {
        let mut names: Vec<String> = rows.iter().map(|r| r.player.clone()).collect();
        names.sort_by_key(|n| n.to_lowercase());
        names.dedup();
        let index = crate::saves::remembered_hero(&names, first)
            .or_else(|| crate::saves::remembered_hero(&names, then))
            .unwrap_or(0);
        Heroes {
            rows,
            names,
            index,
            dirty: true,
            touched: false,
        }
    }

    /// The two names a rebuilt list prefers, best first, given the hero played last
    /// (`remembered`): the hero played last, then the hero shown now - unless the player has
    /// walked the arrows since that game, when the shown hero comes first.
    pub(super) fn preference(&self, remembered: Option<&str>) -> (Option<String>, Option<String>) {
        let shown = self.current().map(str::to_string);
        let played = remembered.map(str::to_string);
        if self.touched {
            (shown, played)
        } else {
            (played, shown)
        }
    }

    pub(super) fn count(&self) -> usize {
        self.names.len()
    }

    /// Every hero name, in the arrows' order (the scenario probe, `pregame.list`).
    pub(super) fn all(&self) -> &[String] {
        &self.names
    }

    pub(super) fn index(&self) -> usize {
        self.index
    }

    pub(super) fn current(&self) -> Option<&str> {
        self.names.get(self.index).map(String::as_str)
    }

    /// The shown hero's saves, newest first.
    pub(super) fn current_rows(&self) -> Vec<sf_ui::SaveRow> {
        let Some(name) = self.current() else {
            return Vec::new();
        };
        self.rows
            .iter()
            .filter(|r| r.player == name)
            .cloned()
            .collect()
    }

    /// Move to the previous (`-1`) or next (`1`) hero; the ends do not wrap (the left arrow is
    /// off at the first hero, as in the capture). `false` when there is nowhere to go.
    pub(super) fn step(&mut self, delta: i32) -> bool {
        let next = self.index as i64 + i64::from(delta);
        if next < 0 || next >= self.names.len() as i64 {
            return false;
        }
        self.index = next as usize;
        self.dirty = true;
        self.touched = true;
        true
    }

    /// The hero as the creation screen's preview dresses it, by name and newest level; the shown
    /// save's own head and sex come from `shown_hero_look`, its items from
    /// `shown_hero_equipment`.
    pub(super) fn choice(&self) -> Option<AvatarChoice> {
        let name = self.current()?.to_string();
        let level = self
            .current_rows()
            .iter()
            .map(|r| r.level)
            .find(|l| *l > 0)
            .unwrap_or(1);
        Some(AvatarChoice {
            name,
            level,
            ..AvatarChoice::default()
        })
    }
}

impl Shell {
    /// The hero a rebuilt list shows first, and the one after it (see [`Heroes::preference`]).
    pub(super) fn hero_preference(&self) -> (Option<String>, Option<String>) {
        self.pregame_heroes
            .preference(self.last_avatar().as_deref())
    }

    /// Rebuild the heroes from the parsed rows of the save folders and show the selected one.
    pub(super) fn apply_pregame_heroes(&mut self, rows: Vec<sf_ui::SaveRow>) {
        let (first, then) = self.hero_preference();
        let touched = self.pregame_heroes.touched;
        self.pregame_heroes = Heroes::from_rows(rows, first.as_deref(), then.as_deref());
        self.pregame_heroes.touched = touched;
        self.show_current_hero();
    }

    /// What the campaign screen shows, for the scenario probe: the hero's name, its index, the
    /// number of saved heroes, whether the delete question is up, and the rows listed.
    pub(crate) fn pregame_probe(&self) -> (String, usize, usize, bool, usize, Vec<String>) {
        let confirming = self
            .pregame
            .as_ref()
            .is_some_and(|ui| ui.screen.confirm_open());
        let rows = self
            .saveload
            .as_ref()
            .map_or(0, |ui| ui.window.entries().len());
        (
            self.pregame_heroes.current().unwrap_or("").to_string(),
            self.pregame_heroes.index(),
            self.pregame_heroes.count(),
            confirming,
            rows,
            self.pregame_heroes.all().to_vec(),
        )
    }

    /// Put the shown hero's saves in the list and its name and arrows on the screen.
    fn show_current_hero(&mut self) {
        let rows = self.pregame_heroes.current_rows();
        if let Some(ui) = self.saveload.as_mut() {
            ui.window.set_entries(rows);
        }
        self.pregame_heroes.dirty = true;
        if let Some(ui) = self.pregame.as_mut() {
            ui.screen.touch_list();
        }
    }

    /// Push the hero state onto the screen widgets, once after a change.
    pub(super) fn sync_hero_widgets(&mut self) {
        if !self.pregame_heroes.dirty {
            return;
        }
        self.pregame_heroes.dirty = false;
        let name = self.pregame_heroes.current().unwrap_or("").to_string();
        let (index, count) = (self.pregame_heroes.index(), self.pregame_heroes.count());
        // The screen's kept picture is brought up to date later, where it is drawn: the setters
        // mark the nodes, and the lend to the click worker (or the window's draw) repaints only
        // the damaged areas (menuperf-r59, UI-TREE-14). The list's rows change with the hero.
        if let Some(ui) = self.pregame.as_mut() {
            ui.screen.set_hero_name(&name);
            ui.screen.set_hero_nav(index, count);
            ui.screen.touch_list();
        }
    }

    /// An arrow: the previous or next hero (`0x00A06500`).
    pub(super) fn pregame_step_hero(&mut self, delta: i32) {
        if self.pregame_heroes.step(delta) {
            self.show_current_hero();
            self.note(format!(
                "pre-game: hero {}",
                self.pregame_heroes.current().unwrap_or("-")
            ));
        }
    }

    /// Delete Character, after the confirm: remove every save of the shown hero that lies in
    /// OpenForce's own save folder (the install's and the original's folders stay untouched).
    /// The list is then rebuilt and the first hero shows (`0x00A06210`).
    pub(super) fn delete_current_hero(&mut self) {
        let Some(name) = self.pregame_heroes.current().map(str::to_string) else {
            return;
        };
        let Some(result) = self.hero_deletion(&name, false) else {
            return;
        };
        let removed = result.removed.len();
        for problem in &result.failed {
            self.note(format!("pre-game: could not delete {problem}"));
        }
        self.note(format!(
            "pre-game: deleted the hero {name} ({removed} files, {} left in the original's folders)",
            result.protected
        ));
        self.forget_avatar(&name);
        self.pregame_heroes.index = 0;
        self.pregame_heroes.names.retain(|n| *n != name);
        self.invalidate_save_rows();
        if let Some(ui) = self.saveload.as_mut() {
            ui.window.set_entries(Vec::new());
            ui.rows_ready = false;
        }
        self.pregame_heroes = Heroes::default();
        self.sync_pregame_rows();
        self.pregame_heroes.dirty = true;
    }

    /// What deleting the hero `name` removes (`dry_run`: would remove) and what it leaves
    /// (SAVE-01-D1). Only OpenForce's own save root is ever deleted from: the install's `save\`
    /// and the original's `Documents\SpellForce` are protected even when a player points the
    /// save folder into one of them. `None` when this run has no save folder.
    pub(super) fn hero_deletion(
        &self,
        name: &str,
        dry_run: bool,
    ) -> Option<crate::saves::HeroDeletion> {
        let list_dir = self.save_dir().ok()?;
        let configured = self
            .settings
            .get_str("Game", "SaveDir")
            .filter(|value| !value.is_empty())
            .map(PathBuf::from);
        let root =
            crate::saves::save_root(self.options.save_dir.as_deref(), configured.as_deref())?;
        let mut protected = vec![self.options.install.join("save")];
        if let Some(home) = std::env::var_os("USERPROFILE").or_else(|| std::env::var_os("HOME")) {
            protected.push(PathBuf::from(home).join("Documents").join("SpellForce"));
        }
        let char_dirs: Vec<PathBuf> = crate::saves::char_dir_of(&root).into_iter().collect();
        // The folders the list also reads that are not ours: their saves of the hero stay.
        let read_only: Vec<PathBuf> = self
            .save_list_dirs()
            .into_iter()
            .filter(|d| {
                !crate::saves::same_or_inside(d, &root)
                    || protected.iter().any(|p| crate::saves::same_or_inside(d, p))
            })
            .collect();
        Some(crate::saves::delete_hero(
            name,
            &list_dir,
            &char_dirs,
            std::slice::from_ref(&root),
            &protected,
            &read_only,
            dry_run,
        ))
    }

    /// The equipment the shown hero's 3-D preview wears: the selected save's slots (the engine
    /// rebuilds the figure from the selected record, UI-01-90), else the hero's newest save's,
    /// else none (the default look). An empty array dresses the default body, so an all-empty
    /// array is no equipment either.
    pub(crate) fn shown_hero_equipment(&self) -> Option<[u16; 16]> {
        let worn = |items: &[u16]| -> Option<[u16; 16]> {
            let worn: [u16; 16] = items.try_into().ok()?;
            worn.iter().any(|item| *item != 0).then_some(worn)
        };
        // The import panel's picked avatar (0x00A0A470 -> 0x00A04280); before a pick the figure
        // stays the load panel's.
        if let Some(avatar) = self.import_highlighted() {
            return worn(&avatar.equipment);
        }
        let slots = |row: &sf_ui::SaveRow| worn(&row.equipment);
        self.selected_save()
            .and_then(slots)
            .or_else(|| self.pregame_heroes.current_rows().first().and_then(slots))
    }

    /// The shown figure's sex and head, from the same save as its items: 0x00A04280 hands the
    /// picked save's whole figure record to the display (0x00A338E0), look and items alike.
    pub(crate) fn shown_hero_look(&self) -> Option<sf_ui::SaveLook> {
        if let Some(avatar) = self.import_highlighted() {
            return avatar.look;
        }
        self.selected_save().and_then(|row| row.look).or_else(|| {
            self.pregame_heroes
                .current_rows()
                .iter()
                .find_map(|r| r.look)
        })
    }

    /// The load panel's selected row.
    fn selected_save(&self) -> Option<&sf_ui::SaveRow> {
        self.saveload
            .as_ref()
            .and_then(|w| w.window.selected())
            .and_then(|i| {
                self.saveload
                    .as_ref()
                    .and_then(|w| w.window.entries().get(i))
            })
    }

    /// The import panel's picked avatar, while the panel is open and a row is picked.
    fn import_highlighted(&self) -> Option<&sf_ui::ImportEntry> {
        self.pregame.as_ref()?.screen.import_highlighted()
    }

    /// The shown hero's 3-D figure over the left panel as a patch of `base` (see
    /// [`CreatorPreview::draw_patch`]): the window writes it over the shared picture.
    pub(super) fn hero_preview_patch(
        &mut self,
        base: &sf_render::gpu::Frame,
        view: Viewport,
    ) -> Option<sf_render::ImagePatch> {
        // The question dims the screen and sits over the figure: the figure waits behind it.
        if self
            .pregame
            .as_ref()
            .is_some_and(|ui| ui.screen.confirm_open())
        {
            return None;
        }
        // A picked avatar is shown whether or not this campaign has a hero of its own.
        let mut choice = self
            .pregame_heroes
            .choice()
            .or_else(|| self.import_highlighted().map(|_| Default::default()))?;
        if let Some(look) = self.shown_hero_look() {
            choice.female = look.female;
            choice.head = look.head;
        }
        let equipment = self.shown_hero_equipment();
        let mut preview = self.make_preview()?;
        let shown = match self.boot.as_ref() {
            Some(boot) => preview
                .update(&choice, &boot.catalogs, equipment.as_ref())
                .and_then(|()| preview.draw_patch(base, view, sf_ui::pregame::hero_preview_rect())),
            None => Ok(None),
        };
        match shown {
            Ok(patch) => {
                self.preview_cache = Some(Box::new(preview));
                patch
            }
            Err(e) => {
                eprintln!("spellforce: note: hero preview failed: {e}");
                // Kept: a new preview would open the art again on this thread every frame.
                self.preview_cache = Some(Box::new(preview));
                None
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn row(player: &str, label: &str, level: u8) -> sf_ui::SaveRow {
        sf_ui::SaveRow {
            label: label.to_string(),
            map: String::new(),
            level,
            timestamp: 1,
            is_char: false,
            player: player.to_string(),
            frame: None,
            equipment: Vec::new(),
            look: None,
            damaged: None,
            tuning: None,
            path: String::new(),
        }
    }

    #[test]
    fn the_arrows_walk_the_sorted_heroes_without_wrapping() {
        let rows = vec![
            row("Zed", "a", 3),
            row("Fritz", "b", 2),
            row("Fritz", "c", 2),
        ];
        let mut heroes = Heroes::from_rows(rows, None, None);
        assert_eq!(heroes.count(), 2);
        assert_eq!(heroes.current(), Some("Fritz"));
        assert_eq!(heroes.current_rows().len(), 2);
        assert!(!heroes.step(-1));
        assert!(heroes.step(1));
        assert_eq!(heroes.current(), Some("Zed"));
        assert_eq!(heroes.current_rows().len(), 1);
        assert!(!heroes.step(1));
    }

    #[test]
    fn a_rebuild_keeps_the_shown_hero() {
        let rows = vec![row("A", "x", 1), row("B", "y", 4)];
        let heroes = Heroes::from_rows(rows, Some("B"), Some("A"));
        assert_eq!(
            heroes.current(),
            Some("B"),
            "the shown hero wins over the memory"
        );
        assert_eq!(heroes.choice().map(|c| c.level), Some(4));
    }

    #[test]
    fn the_hero_played_last_outranks_the_shown_one_until_the_arrows_are_used() {
        let rows = vec![row("Anna", "x", 1), row("Zed", "z", 2)];
        let mut heroes = Heroes::from_rows(rows, None, None);
        assert_eq!(heroes.current(), Some("Anna"));
        // Untouched: a rebuild goes to the hero played last, the shown hero is the fallback.
        assert_eq!(
            heroes.preference(Some("Zed")),
            (Some("Zed".to_string()), Some("Anna".to_string()))
        );
        // The player walked the arrows: the shown hero is the player's own pick.
        assert!(heroes.step(1));
        assert_eq!(
            heroes.preference(Some("Anna")),
            (Some("Zed".to_string()), Some("Anna".to_string()))
        );
    }

    #[test]
    fn the_hero_played_last_is_preselected_and_a_deleted_one_leaves_the_first() {
        let rows = vec![row("Anna", "x", 1), row("Bert", "y", 4), row("Zed", "z", 2)];
        let heroes = Heroes::from_rows(rows.clone(), None, Some("zed"));
        assert_eq!(heroes.current(), Some("Zed"), "case does not matter");
        assert_eq!(heroes.index(), 2);
        // A hero that is gone (deleted since) falls back to the first one.
        let gone = Heroes::from_rows(rows.clone(), None, Some("Deleted"));
        assert_eq!((gone.current(), gone.index()), (Some("Anna"), 0));
        // Nothing remembered: the first hero.
        assert_eq!(Heroes::from_rows(rows, None, None).index(), 0);
        // No heroes at all: nothing selected, no panic.
        assert_eq!(
            Heroes::from_rows(Vec::new(), None, Some("Zed")).current(),
            None
        );
    }
}
