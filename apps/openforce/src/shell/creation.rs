// SPDX-License-Identifier: GPL-3.0-or-later
//! The character creation screen and its hero preview.

use super::*;

/// A scenario's `set avatar_head` (FACE-02-43): `(female, head)` the created hero takes. Set
/// once at start; `None` leaves the screen's choice.
static FORCED_HEAD: std::sync::Mutex<Option<(bool, u16)>> = std::sync::Mutex::new(None);

/// Force the created hero's head for a scenario run (`None`: the creation screen decides).
pub(crate) fn force_avatar_head(head: Option<(bool, u16)>) {
    if let Ok(mut forced) = FORCED_HEAD.lock() {
        *forced = head;
    }
}

fn forced_avatar_head() -> Option<(bool, u16)> {
    FORCED_HEAD.lock().ok().and_then(|f| *f)
}

/// The character-creation screen; its widget tree keeps the window-sized picture (UI-TREE-14).
pub(super) struct CreatorUi {
    pub(super) screen: CharCreate,
    /// The 3-D hero preview, when the install's art and a GPU are there.
    pub(super) preview: Option<CreatorPreview>,
    /// The campaign the screen was built for and whether it is the free game's hero step: the
    /// screen is reused while they match (`J6`: a rebuild loads the frame's art, ~270 ms on the
    /// window thread).
    pub(super) campaign: sf_ui::Campaign,
    pub(super) free_game: bool,
}

/// The hero preview of the creation screen (UI-01-21, `dvDetailViewMain`): the dressed hero model
/// in its own offscreen view, laid over the screen's image at the preview rectangle.
pub(super) struct CreatorPreview {
    /// The install's art the hero is dressed from, owned (it is `Send`, not `Sync`): the preview
    /// is built on a worker thread and handed to the window thread (perf3-r68).
    pub(super) art: sf_render::Art,
    pub(super) view: sf_render::HeroPreview,
    /// What the shown model was dressed from: head, sex, school, specialisation and the
    /// equipment the model wears (the campaign screen dresses the saved hero's slots).
    pub(super) shown: Option<(u16, bool, u8, u8, u64)>,
    pub(super) started: Instant,
    /// The Face button is chosen: the picture is the face and shoulders (the original's display
    /// flag `+0x2C4`, PLAY-01-20). Set by the creation screen before each draw.
    pub(super) face_close_up: bool,
}

/// How many times larger than the preview rectangle the figure is drawn for the face close-up
/// (ours, draft: the engine's face camera is not decoded; the picture is the figure drawn at
/// this scale and cropped to its head and shoulders, which needs no change in `sf-render`).
const FACE_ZOOM: u32 = 4;
/// The largest side the close-up draws at before cropping.
const FACE_MAX_SIDE: u32 = 4096;
/// How much of the figure's drawn height lies above its head: the preview frames the figure
/// with 4 % of the height free above it (`hero_preview::FILL`), plus a margin of 8 % of the
/// rectangle's own height.
const FIGURE_TOP: f32 = 0.04;
const FACE_MARGIN: f32 = 0.08;

/// The close-up's draw scale for a `w` x `h` rectangle: [`FACE_ZOOM`], less when the large
/// picture would pass [`FACE_MAX_SIDE`].
fn face_zoom(w: u32, h: u32) -> u32 {
    (FACE_MAX_SIDE / w.max(h).max(1)).clamp(1, FACE_ZOOM)
}

/// The `w` x `h` window of `big` (the figure drawn `face_zoom` times larger) that holds the
/// head and shoulders: centred across, from just above the head down.
fn face_crop(big: &sf_render::gpu::Frame, w: u32, h: u32) -> sf_render::gpu::Frame {
    let x0 = big.width.saturating_sub(w) / 2;
    let top = FIGURE_TOP * big.height as f32 - FACE_MARGIN * h as f32;
    let y0 = (top.max(0.0) as u32).min(big.height.saturating_sub(h));
    let cols = w.min(big.width) as usize;
    let rows = h.min(big.height) as usize;
    let mut rgba8 = Vec::with_capacity(cols * rows * 4);
    for row in 0..rows {
        let at = ((y0 as usize + row) * big.width as usize + x0 as usize) * 4;
        if let Some(line) = big.rgba8.get(at..at + cols * 4) {
            rgba8.extend_from_slice(line);
        }
    }
    sf_render::gpu::Frame {
        width: cols as u32,
        height: rgba8.len() as u32 / (cols as u32 * 4).max(1),
        rgba8,
    }
}

/// One texel of the hero over the screen's art. The figure is drawn on a transparent background:
/// it is blended over the screen's own picture (the original's snowy field shows behind the hero,
/// not a black plate).
fn blend_hero_texel(d: &mut [u8; 4], s: [u8; 4]) {
    let [sr, sg, sb, sa] = s;
    let a = f32::from(sa) / 255.0;
    if a <= 0.0 {
        return;
    }
    let [dr, dg, db, da] = d;
    let mix = |src: u8, dst: u8| (f32::from(src) * a + f32::from(dst) * (1.0 - a)).round() as u8;
    *dr = mix(sr, *dr);
    *dg = mix(sg, *dg);
    *db = mix(sb, *db);
    *da = 255;
}

/// A fingerprint of an equipment array: any worn change must rebuild the model.
fn equipment_key(slots: &[u16; 16]) -> u64 {
    slots.iter().fold(0u64, |acc, slot| {
        (acc << 5) | (acc >> 59) ^ u64::from(*slot)
    })
}

/// The hero preview's close-up flag: the creation screen's Face button, on **both** its panels.
/// The engine's display flag is the Body/Face state, and the predefined panel's refresh
/// (`0x00A04140`) draws its figure with the create panel's Face flag (PLAY-01-20, PLAY-01-21);
/// the panel's mode is not a condition. The Face button did show the head arrows on the
/// predefined panel while the whole figure stayed (pt-bow3 Y1).
pub(super) fn preview_face_close_up(screen: &sf_ui::charcreate::CharCreate) -> bool {
    screen.face_mode()
}

/// What a shown model was dressed from (see [`CreatorPreview::shown`]).
pub(super) type PreviewKey = (u16, bool, u8, u8, u64);

/// The key of the model `choice` (wearing `equipment`) dresses.
pub(super) fn preview_key(choice: &AvatarChoice, equipment: Option<&[u16; 16]>) -> PreviewKey {
    (
        choice.head,
        choice.female,
        choice.archetype.school(),
        choice.spec,
        equipment.map(equipment_key).unwrap_or(0),
    )
}

/// The figure the preview dresses for `choice`: the new avatar, wearing `equipment` when given
/// (the campaign screen's saved hero wears what its save recorded, SAVE-01-04).
pub(super) fn dressed_figure(
    choice: &AvatarChoice,
    catalogs: &Catalogs,
    equipment: Option<&[u16; 16]>,
) -> Option<sf_game::Figure> {
    let mut figure = catalogs.new_avatar(choice, sf_game::Cell::new(0, 0))?;
    if let Some(slots) = equipment {
        figure.equipment = *slots;
    }
    Some(figure)
}

/// The template stem the campaign start loads for predefined hero `stem` (the Shadow of the
/// Phoenix's numbers take the side's suffix, PLAY-01-09).
pub(super) fn template_stem(stem: &str, sotp: bool, side: sf_ui::Side) -> String {
    if sotp {
        let suffix = match side {
            sf_ui::Side::PhoenixGem => 'p',
            sf_ui::Side::ShadowBlade => 's',
        };
        format!("{stem}{suffix}")
    } else {
        stem.to_string()
    }
}

/// What the preview shows for the predefined hero `stem`: the template's own figure wearing its
/// kit (P4: the preview used to dress the creation screen's default hero, so the wizard, the
/// fighter and the archer looked alike), its key and its look.
pub(super) fn predefined_preview(
    catalogs: &Catalogs,
    stem: &str,
) -> Option<(PreviewKey, sf_game::Figure, AvatarChoice)> {
    let hero = catalogs.predefined.get(stem)?;
    let figure = catalogs.template_avatar(hero, "", sf_game::Cell::new(0, 0))?;
    let key = preview_key(&hero.choice, Some(&figure.equipment));
    Some((key, figure, hero.choice.clone()))
}

/// Open the install's art (the paks with this run's mods mounted on top, so the preview shows the
/// figures the mods redefine, `docs/MODS.md` §3a) and the preview's GPU view. Runs on any thread:
/// the warm-up calls it on a worker (perf3-r68). The error is the note to show.
pub(super) fn build_preview(
    install: &std::path::Path,
    db: &sf_data::Database,
) -> Result<CreatorPreview, String> {
    let opening = Instant::now();
    let art = crate::play::art_with_mods(install, &sf_mod::mods_root(install), db)
        .map_err(|e| format!("no hero preview: {e}"))?;
    if crate::perf_probe::profiling() {
        eprintln!(
            "profile: hero preview art {:.1} ms",
            opening.elapsed().as_secs_f64() * 1000.0
        );
    }
    match sf_render::HeroPreview::new() {
        Ok(Some(view)) => Ok(CreatorPreview {
            art,
            view,
            shown: None,
            started: Instant::now(),
            face_close_up: false,
        }),
        Ok(None) => Err("no hero preview: no GPU adapter".to_string()),
        Err(e) => Err(format!("no hero preview: {e}")),
    }
}

impl CreatorPreview {
    /// Dress the hero for `choice` when the head, the sex, the school or the equipment changed
    /// since the model was made. `equipment` replaces the new avatar's starter slots (the
    /// campaign screen's saved hero wears what its save recorded, SAVE-01-04).
    pub(super) fn update(
        &mut self,
        choice: &AvatarChoice,
        catalogs: &Catalogs,
        equipment: Option<&[u16; 16]>,
    ) -> R<()> {
        let key = preview_key(choice, equipment);
        if self.shown == Some(key) {
            return Ok(());
        }
        let figure = dressed_figure(choice, catalogs, equipment);
        self.show(key, figure, choice)
    }

    /// Show `figure` (the hero `choice` makes, [`dressed_figure`]) under `key`: the half of
    /// [`CreatorPreview::update`] that needs no catalogs, so a worker thread can run it.
    pub(super) fn show(
        &mut self,
        key: PreviewKey,
        figure: Option<sf_game::Figure>,
        choice: &AvatarChoice,
    ) -> R<()> {
        self.shown = Some(key);
        let Some(figure) = figure else {
            return Ok(());
        };
        let look = sf_render::HeroLook {
            head: choice.head,
            female: choice.female,
        };
        let Some(recipe) = self.art.dress(&figure, look) else {
            return Ok(());
        };
        let started = Instant::now();
        let model = sf_render::FigureModel::load(&self.art, &recipe)?;
        let loaded = started.elapsed();
        self.view.set_model(model)?;
        if crate::perf_probe::profiling() {
            eprintln!(
                "profile: hero preview model: load {:.1} ms, set {:.1} ms",
                loaded.as_secs_f64() * 1000.0,
                (started.elapsed() - loaded).as_secs_f64() * 1000.0
            );
        }
        Ok(())
    }

    /// The preview rectangle of `base` with the idle-animated hero blended in, as a patch the
    /// window writes over the shared picture (the same pixels [`CreatorPreview::draw_in`] leaves
    /// in the picture, without copying the picture). `None` when nothing is drawn.
    pub(super) fn draw_patch(
        &mut self,
        base: &sf_render::gpu::Frame,
        view: Viewport,
        rect: sf_render::hud::Rect,
    ) -> R<Option<sf_render::ImagePatch>> {
        let (sx, sy) = (
            view.width as f32 / CANVAS_WIDTH as f32,
            view.height as f32 / CANVAS_HEIGHT as f32,
        );
        let x0 = (rect.x as f32 * sx).round() as u32;
        let y0 = (rect.y as f32 * sy).round() as u32;
        let w = (rect.w as f32 * sx).round() as u32;
        let h = (rect.h as f32 * sy).round() as u32;
        let seconds = if crate::scenario::is_pinned() {
            30.0
        } else {
            self.started.elapsed().as_secs_f32()
        };
        let picture = if self.face_close_up {
            let zoom = face_zoom(w, h);
            let Some(big) = self
                .view
                .render(seconds, w.max(1) * zoom, h.max(1) * zoom)?
            else {
                return Ok(None);
            };
            face_crop(&big, w.max(1), h.max(1))
        } else {
            let Some(picture) = self.view.render(seconds, w.max(1), h.max(1))? else {
                return Ok(None);
            };
            picture
        };
        // The rows of the rectangle the picture and the base both have.
        let cols = picture.width.min(base.width.saturating_sub(x0));
        let rows = picture.height.min(h).min(base.height.saturating_sub(y0));
        if cols == 0 || rows == 0 {
            return Ok(None);
        }
        let mut patch = Vec::with_capacity(cols as usize * rows as usize * 4);
        for row in 0..rows {
            let at = ((y0 + row) * base.width + x0) as usize * 4;
            let Some(under) = base.rgba8.get(at..at + cols as usize * 4) else {
                return Ok(None);
            };
            let Some(over) = picture
                .rgba8
                .get((row * picture.width) as usize * 4..(row * picture.width + cols) as usize * 4)
            else {
                return Ok(None);
            };
            let start = patch.len();
            patch.extend_from_slice(under);
            let Some(tail) = patch.get_mut(start..) else {
                return Ok(None);
            };
            let (dst, _) = tail.as_chunks_mut::<4>();
            let (src, _) = over.as_chunks::<4>();
            for (d, s) in dst.iter_mut().zip(src) {
                blend_hero_texel(d, *s);
            }
        }
        Ok(Some(sf_render::ImagePatch {
            x: x0,
            y: y0,
            frame: sf_render::gpu::Frame {
                width: cols,
                height: rows,
                rgba8: patch,
            },
        }))
    }

    /// Lay the hero over `frame` in `rect` (canvas pixels) of a window of `view`: the patch of
    /// [`CreatorPreview::draw_patch`] written into the picture itself (the warm screens, which
    /// keep a picture of their own).
    pub(super) fn draw_in(
        &mut self,
        frame: &mut sf_render::gpu::Frame,
        view: Viewport,
        rect: sf_render::hud::Rect,
    ) -> R<()> {
        let Some(patch) = self.draw_patch(frame, view, rect)? else {
            return Ok(());
        };
        let row_bytes = patch.frame.width as usize * 4;
        for row in 0..patch.frame.height {
            let at = ((patch.y + row) * frame.width + patch.x) as usize * 4;
            let src = patch
                .frame
                .rgba8
                .get(row as usize * row_bytes..(row as usize + 1) * row_bytes);
            if let (Some(src), Some(dst)) = (src, frame.rgba8.get_mut(at..at + row_bytes)) {
                dst.copy_from_slice(src);
            }
        }
        Ok(())
    }
}

/// The kit words of a picked predefined hero (UI-01-305): the premade flag, and the
/// list's index, which names the template `<family>_<index + 1>` (`PDS_%02d`,
/// `PDC3_%02ds`/`p`, `0x00A04140`).
pub(super) fn predefined_kit(stem: &str) -> sf_gamesave::fresh::GameKit {
    let number: String = stem
        .rsplit('_')
        .next()
        .unwrap_or_default()
        .chars()
        .take_while(char::is_ascii_digit)
        .collect();
    sf_gamesave::fresh::GameKit {
        premade: true,
        kit: number.parse::<u8>().unwrap_or(1).saturating_sub(1),
    }
}

/// Whether the hero's points are spent by the auto-set alone (UI-01-312): a predefined
/// hero (`+0x21C`) of any game but the Shadow of the Phoenix (`CAppMenu+0x49C` 2,
/// `0x00599040`), outside the tutorial (`+0x224`, `0x009DEF60`).
pub(super) fn autoset_only(
    kit: sf_gamesave::fresh::GameKit,
    game_type: GameType,
    tutorial: bool,
) -> bool {
    kit.premade && game_type != GameType::ShadowOfThePhoenix && !tutorial
}

#[cfg(test)]
mod kit_tests {
    /// UI-01-305: the kit index is the picked template's number less one, both families,
    /// the add-on's side suffix aside.
    /// UI-01-312: the auto-set belongs to predefined heroes outside the Shadow of the
    /// Phoenix and the tutorial.
    #[test]
    fn the_auto_set_is_a_predefined_heros() {
        use super::{autoset_only, GameType};
        let premade = super::predefined_kit("pds_02");
        let created = sf_gamesave::fresh::GameKit::default();
        for kind in [
            GameType::OrderOfDawn,
            GameType::BreathOfWinter,
            GameType::FreeGame,
        ] {
            assert!(autoset_only(premade, kind, false), "{kind:?}");
            assert!(!autoset_only(created, kind, false), "{kind:?}");
            assert!(!autoset_only(premade, kind, true), "{kind:?}: tutorial");
        }
        assert!(!autoset_only(premade, GameType::ShadowOfThePhoenix, false));
    }

    #[test]
    fn a_predefined_template_names_its_kit_index() {
        for (stem, kit) in [
            ("pds_01", 0),
            ("pds_03", 2),
            ("pdc3_04p", 3),
            ("pdc3_08s", 7),
        ] {
            let got = super::predefined_kit(stem);
            assert!(got.premade, "{stem}");
            assert_eq!(got.kit, kit, "{stem}");
        }
    }
}

impl Shell {
    /// The prologue's end (PLAY-01-17): **the campaign is started again**, it is not a map change.
    ///
    /// Read from the engine: `0x005855A0` (the platform-init callback, gated on `is_tutorial`,
    /// getter `0x00575D80` = `CAppMenu`'s `GameInfo +0x224`) calls `0x0059A730`, which resets the
    /// in-game UI and calls `0x00575C70` before `AppMenu::StartGame` (`0x00583560` -> `0x00599040`).
    /// `0x00575C70` is the hand-over: it restores the **whole** avatar (`AC82 := AC82_1`,
    /// `+0x12C`, the snapshot `0x00576040` took of the created hero **before** the prologue's
    /// template was applied), sets start mode 2 (the slot's starter kit), start kind 3 (a campaign
    /// map from a fresh player database) and is-tutorial 0, and names the campaign's map and kit.
    /// So nothing of the prologue's player database crosses: no level or experience, no attributes
    /// (his own allocation), no skills or spells (his school's), no worn set, bag, purse, quests,
    /// plans or bind points (the slot's kit and the campaign's own start). The prologue-played and
    /// the prologue-skipped game therefore differ only in the prologue having happened.
    ///
    /// OpenForce does the same by dropping the map change: the campaign map is loaded as a new
    /// game's first map, through the same start code a skipped prologue takes.
    pub(super) fn prologue_hand_over(&mut self) {
        if let Some(travel) = self.travel.take() {
            self.travel = self.prologue_gate(travel);
        }
    }

    /// The prologue's hand-over at the one place a map change is decided, before anything is
    /// built from it: `travel` is the change just prepared. Returns the travel to keep - the
    /// same one when the prologue is not over, `None` when it ended (the campaign then starts
    /// as a new game, nothing of `travel`'s carry crosses). Every route of a map change calls
    /// this before it starts the build worker: the cloaked change starts its worker at the
    /// pan's first frame, long before [`Shell::start_loading`], and a hand-over done there came
    /// after the worker had taken the prologue's carry (TUT-1: Greyfell was built from
    /// Tahira's figure, plans and spellbook).
    pub(super) fn prologue_gate(&mut self, travel: Travel) -> Option<Travel> {
        if !self.tutorial {
            return Some(travel);
        }
        let Some(created) = self.prologue_avatar.take() else {
            return Some(travel);
        };
        self.options.map = Some(travel.map);
        self.options.load = None;
        self.avatar = Some(created.clone());
        self.tutorial = false;
        // The prologue's tips are not the campaign hero's notice history (X1).
        crate::scenario::observe::forget_notices();
        self.note(format!(
            "prologue over: the campaign starts on {} with the created hero {} (nothing of the \
             prologue's player state crosses)",
            travel.title, created.name
        ));
        None
    }
}

impl Shell {
    /// MainMenu -> CharCreate: a fresh creation screen over the install's art, listing the
    /// characters saved in the install's `save\CHAR`.
    /// The predefined panel's heroes: the `pds_01..03` templates' summaries (round 47, item
    /// 12). A stem the catalog lacks is skipped; all three missing is an error (the caller
    /// falls back to the import path).
    pub(super) fn predefined_panel(&mut self) -> R<()> {
        // The base campaign's shipped heroes (`pds_01..03`: black mage, heavy fighter, archer)
        // and the Shadow of the Phoenix's level-28 builds (`pdc3_*`, PLAY-01-09): the wizard is
        // the black magic caster (01, Int 94), the fighter the heavy combat build (04, Str 80,
        // Heavy Combat 12), the hybrid the ranged/white mix (08, Ranged 10 + White 9) - read
        // from the shipped templates' own builds (the engine's kit-index mapping is the spec's
        // open question, PLAY-01-09). The summaries are the `p` variant's sheet: the `p` and
        // `s` templates of one number share it (the side picks the map and the granted item).
        const BASE_STEMS: [&str; 3] = ["pds_01", "pds_02", "pds_03"];
        const SOTP_STEMS: [&str; 3] = ["pdc3_01p", "pdc3_04p", "pdc3_08p"];
        let (stems, sotp) = match self.game_type {
            GameType::ShadowOfThePhoenix => (SOTP_STEMS, true),
            _ => (BASE_STEMS, false),
        };
        if self.predefined.is_none() {
            let Some(boot) = self.boot.as_ref() else {
                return Err(err(
                    ErrorKind::Schema,
                    "the predefined panel opens after boot",
                ));
            };
            let abilities = match &boot.catalogs.database {
                Some(db) => AbilityNames::from_database(db, sf_data::language::text_language()),
                None => AbilityNames::default(),
            };
            let mut heroes = Vec::new();
            for stem in stems {
                // The stored stem is the template's number without the side's suffix: the
                // outcome appends the `p`/`s` the side toggle holds when the campaign starts.
                let stem = if sotp {
                    stem.trim_end_matches(['p', 's']).to_string()
                } else {
                    stem.to_string()
                };
                let Some(hero) = boot
                    .catalogs
                    .predefined
                    .get(&stem)
                    .or_else(|| boot.catalogs.predefined.get(&format!("{stem}p")))
                else {
                    continue;
                };
                let ability = hero.abilities.first().map(|slots| {
                    let school = slots[0];
                    let spec = slots[1];
                    (abilities.get(school, 0), abilities.get(school, spec))
                });
                let stats = sf_game::avatar::Stat::SCREEN.map(|stat| hero.choice.stat(stat));
                heroes.push((
                    stem,
                    sf_ui::charcreate::PredefinedHero {
                        level: hero.choice.level,
                        ability,
                        stats,
                    },
                ));
            }
            if heroes.is_empty() {
                return Err(err(
                    ErrorKind::Schema,
                    "the install ships no predefined heroes for this campaign",
                ));
            }
            self.predefined = Some(heroes);
        }
        self.open_creator()?;
        self.apply_predefined_panel();
        Ok(())
    }

    /// Put the creation screen on the predefined panel, once it is installed: a click while
    /// the screen is still being built sets [`Shell::pending_predefined`] and the install
    /// applies it (the click itself never blocks).
    pub(super) fn apply_predefined_panel(&mut self) {
        if let Some(ui) = self.creator.as_mut() {
            let heroes = self
                .predefined
                .as_ref()
                .map(|list| list.iter().map(|(_, h)| h.clone()).collect())
                .unwrap_or_default();
            // The kept picture (the warm one) shows the create panel: the tree follows the
            // panel change and repaints what differs.
            ui.screen.set_predefined(heroes);
            self.pending_predefined = false;
        } else {
            self.pending_predefined = true;
        }
    }

    pub(super) fn open_creator(&mut self) -> R<()> {
        let campaign = match self.game_type {
            GameType::OrderOfDawn => sf_ui::Campaign::OrderOfDawn,
            GameType::BreathOfWinter => sf_ui::Campaign::BreathOfWinter,
            GameType::ShadowOfThePhoenix => sf_ui::Campaign::ShadowOfThePhoenix,
            GameType::FreeGame => sf_ui::Campaign::OrderOfDawn,
        };
        let free_game = self.game_type == GameType::FreeGame;
        // The screen is static for a given slot: reuse the built one (`J6`; a rebuild cost
        // ~270 ms of art loading on the window thread). The player's edits stay too.
        if self
            .creator
            .as_ref()
            .is_some_and(|ui| ui.campaign == campaign && ui.free_game == free_game)
        {
            self.enter(Phase::CharCreate);
            if self.pending_predefined {
                self.apply_predefined_panel();
            }
            return Ok(());
        }
        // The warmer may have built and rendered it already (J6): then only the hero preview
        // is left on the window thread.
        let view = Viewport::new(self.last_viewport.0.max(1), self.last_viewport.1.max(1));
        let warmed = self.take_warm_creator(campaign, free_game, view);
        let screen = match warmed {
            Some(screen) => screen,
            None if self.warmer.is_some() => {
                // Not ready: ask the worker and stay on this screen until it is
                // (`next_frame` switches). The click never blocks the window thread.
                self.request_screen(super::warm::WarmRequest::Creator(campaign, free_game));
                self.pending_creator = Some((campaign, free_game));
                self.note("character creation: the screen is being built");
                return Ok(());
            }
            None => {
                self.note_window_build();
                let Some(boot) = self.boot.as_ref() else {
                    return Err(err(
                        ErrorKind::Schema,
                        "character creation opens after boot",
                    ));
                };
                let started = Instant::now();
                let mut loader = self.asset_loader();
                let portable = saves::portable_save_dir();
                let entries = saves::list_characters(&self.options.install, portable.as_deref());
                let abilities = match &boot.catalogs.database {
                    Some(db) => AbilityNames::from_database(db, sf_data::language::text_language()),
                    None => AbilityNames::default(),
                };
                let cap = boot
                    .catalogs
                    .units
                    .as_ref()
                    .map_or(40, |u| u.start_stat_cap());
                let mut screen = CharCreate::new(
                    &mut loader,
                    &boot.strings,
                    abilities,
                    boot.addons,
                    cap,
                    entries,
                    campaign,
                )?;
                if free_game {
                    screen.set_free_game(&boot.strings);
                }
                if crate::perf_probe::profiling() {
                    eprintln!(
                        "profile: creation screen built on the window thread: {:.1} ms",
                        started.elapsed().as_secs_f64() * 1000.0
                    );
                }
                screen
            }
        };
        self.stash_preview();
        let preview = self.make_preview();
        self.creator = Some(Box::new(CreatorUi {
            screen,
            preview,
            campaign,
            free_game,
        }));
        self.enter(Phase::CharCreate);
        Ok(())
    }

    /// Keep the creation screen's hero preview for the next open (`J6`): a new preview would
    /// build its pipelines again (~125 ms on the first frame).
    pub(super) fn stash_preview(&mut self) {
        if let Some(ui) = self.creator.as_mut() {
            if ui.preview.is_some() {
                self.preview_cache = ui.preview.take().map(Box::new);
            }
        }
    }

    /// The hero preview: the install's art and a GPU device (`None`, with a note, without). A
    /// preview built earlier is reused (`J6`: its pipelines are built once per session).
    pub(super) fn make_preview(&mut self) -> Option<CreatorPreview> {
        if let Some(preview) = self.preview_cache.take() {
            return Some(*preview);
        }
        // The warm-up builds the preview on a worker (perf3-r68): a screen that needs it before
        // the worker is done waits for it here (never longer than building it in line).
        if let Some(job) = self.preview_job.take() {
            let waited = Instant::now();
            match job.recv() {
                Ok(Ok(preview)) => {
                    if crate::perf_probe::profiling() {
                        eprintln!(
                            "profile: hero preview taken from its worker (waited {:.1} ms)",
                            waited.elapsed().as_secs_f64() * 1000.0
                        );
                    }
                    return Some(*preview);
                }
                Ok(Err(e)) => {
                    // The worker could not build it; the same build in line would fail alike.
                    self.note(e);
                    self.preview_failed = true;
                    return None;
                }
                Err(_) => {}
            }
        }
        if !self.options.art || self.preview_failed {
            return None;
        }
        let db = self.boot.as_ref()?.catalogs.database.as_deref()?;
        match build_preview(&self.options.install, db) {
            Ok(preview) => Some(preview),
            Err(e) => {
                self.note(e);
                self.preview_failed = true;
                None
            }
        }
    }

    /// The preview of the predefined hero the panel has picked, while the creation screen is on
    /// the predefined panel; `None` on the other panels (they preview the screen's own choice).
    pub(super) fn picked_predefined_preview(
        &self,
    ) -> Option<(PreviewKey, sf_game::Figure, AvatarChoice)> {
        let ui = self.creator.as_ref()?;
        if ui.screen.mode() != sf_ui::charcreate::Mode::Predefined {
            return None;
        }
        let (stem, _) = self
            .predefined
            .as_ref()?
            .get(ui.screen.predefined_choice())?;
        let sotp = self.game_type == GameType::ShadowOfThePhoenix;
        let stem = template_stem(stem, sotp, ui.screen.side());
        predefined_preview(&self.boot.as_ref()?.catalogs, &stem)
    }

    /// What the creation screen decided: start with this avatar, or back to the menu.
    pub(super) fn creation_outcome(&mut self, outcome: Option<CharOutcome>) {
        match outcome {
            Some(CharOutcome::StartPredefined(index)) => {
                // The picked template is the hero: its sheet, kit and ability slots
                // (`start_loading`'s `start_template`), named by the left panel's edit. The
                // Shadow of the Phoenix's number gets the side's suffix (PLAY-01-09): the side
                // picks the start map and the granted item, as for a created hero.
                let name = self
                    .creator
                    .as_ref()
                    .map(|ui| ui.screen.choice().name.trim().to_string())
                    .unwrap_or_default();
                let side = self
                    .creator
                    .as_ref()
                    .map(|ui| ui.screen.side())
                    .unwrap_or_default();
                let Some(list) = self.predefined.as_ref() else {
                    return;
                };
                let Some((stem, _)) = list.get(index) else {
                    return;
                };
                let sotp = self.game_type == GameType::ShadowOfThePhoenix;
                let stem = template_stem(stem, sotp, side);
                let choice = self
                    .boot
                    .as_ref()
                    .and_then(|b| b.catalogs.predefined.get(&stem))
                    .map(|hero| sf_game::avatar::AvatarChoice {
                        name,
                        ..hero.choice.clone()
                    });
                if let Some(choice) = choice {
                    self.avatar = Some(choice);
                    self.start_template = Some(stem.clone());
                    self.hero_kit = predefined_kit(&stem);
                    self.imported = false;
                    // The SotP start is the template's: the side's map (P201/P202) and the
                    // granted item, the level-28 sheet (PLAY-01-09).
                    self.sotp_template = sotp.then_some(stem);
                    self.sotp_side = sotp && side == sf_ui::Side::ShadowBlade;
                    self.tutorial = false;
                    self.prologue_avatar = None;
                    self.stash_preview();
                    self.creator = None;
                    self.profile_campaign_start("predefined character accepted");
                    self.play_intro_then_load();
                }
            }
            Some(CharOutcome::Start(mut choice)) => {
                // The screen's two answers the shell still needs after it closes: whether the
                // picked hero is a saved character (the import path, PLAY-01-10) and, for the
                // Shadow of the Phoenix, the side the toggles hold (PLAY-01-09).
                let (imported, side) = {
                    match self.creator.as_ref() {
                        Some(ui) => (
                            ui.screen.mode() == sf_ui::charcreate::Mode::Load,
                            ui.screen.side(),
                        ),
                        None => (false, sf_ui::Side::default()),
                    }
                };
                self.imported = imported;
                // The kit index is the predefined list's alone (`0x00A06B00`): a created hero's
                // stays 0.
                self.hero_kit = Default::default();
                // A saved character brings its whole avatar, not only the screen's summary.
                self.import_carry = if imported {
                    crate::saves::find_importable(&self.import_dirs(), &choice.name)
                        .map(std::sync::Arc::new)
                } else {
                    None
                };
                // The created SotP hero is given its own predefined template (PLAY-01-09); an
                // imported one takes none (start mode 3, PLAY-01-10).
                self.sotp_template = if imported {
                    None
                } else {
                    self.game_type
                        .sotp_template_stem(choice.archetype.school(), side)
                };
                // A free game has no creation screen; the type's default (the Phoenix Gem)
                // stands for the other slots.
                self.sotp_side = side == sf_ui::Side::ShadowBlade;
                // "Skip Prologue" is the slot-0 screen's switch (UI-01-41): its map and hero.
                // The addon slots skip it whatever the box says (PLAY-01-06).
                // A custom campaign has its own start (MOD-02-13): no prologue, no tutorial map.
                let custom = self.custom.is_some();
                let skip = !custom
                    && self.game_type.campaign_slot() == Some(0)
                    && self
                        .creator
                        .as_ref()
                        .is_some_and(|ui| ui.screen.skip_prologue());
                self.tutorial = !custom && !skip && self.game_type.campaign_slot() == Some(0);
                // The hero the screen made is the campaign's avatar; the prologue runs its own
                // (`FT_Tutorial.des`) and hands back to the created one when its map is left
                // (PLAY-01-17). Keep the created hero whole: its sheet, head and sex are what the
                // campaign continues with, the prologue only lends its map avatar the name.
                self.prologue_avatar = None;
                if self.tutorial {
                    self.prologue_avatar = Some(choice.clone());
                    let template = self
                        .boot
                        .as_ref()
                        .and_then(|b| b.catalogs.tutorial.as_ref())
                        .map(|t| t.choice.clone());
                    match template {
                        Some(hero) => {
                            choice = AvatarChoice {
                                name: choice.name.clone(),
                                ..hero
                            };
                        }
                        None => {
                            self.note("the tutorial hero (FT_Tutorial.des) is not in the install");
                        }
                    }
                }
                let start = match self.game_type {
                    _ if self.custom.is_some() => {
                        let map = self
                            .options
                            .map
                            .as_ref()
                            .and_then(|m| m.file_stem())
                            .map_or_else(String::new, |s| s.to_string_lossy().into_owned());
                        format!("{map}.map (custom campaign), its starter kit")
                    }
                    GameType::OrderOfDawn if self.tutorial => {
                        "tutorial.map, FT_Tutorial hero".to_string()
                    }
                    GameType::OrderOfDawn => "000_Greyfell.map, starter kit".to_string(),
                    GameType::BreathOfWinter => {
                        "P101_Mirraw_Thur.map, addon campaign kit".to_string()
                    }
                    GameType::ShadowOfThePhoenix => match (&self.sotp_template, self.sotp_side) {
                        (Some(template), side) => format!(
                            "{template}, {}, P201_Blackwater_Coast.map",
                            if side { "Shadow Blade" } else { "Phoenix Gem" }
                        ),
                        (None, false) => "P201_Blackwater_Coast.map, imported hero".to_string(),
                        (None, true) => "P202_City_Of_Souls.map, imported hero".to_string(),
                    },
                    GameType::FreeGame => "free game".to_string(),
                };
                let how = match (imported, skip) {
                    (true, _) => "imported character",
                    (false, true) => "Skip Prologue",
                    (false, false) => "prologue",
                };
                self.note(format!("start: {start} ({how})"));
                self.note(format!(
                    "character: {} (school {}, specialisation {}, level {})",
                    choice.name,
                    choice.archetype.school(),
                    choice.spec,
                    choice.level
                ));
                if let Some((female, head)) = forced_avatar_head() {
                    choice.female = female;
                    choice.head = head;
                }
                self.avatar = Some(choice);
                self.stash_preview();
                self.creator = None;
                if self.game_type == GameType::FreeGame {
                    // The free game's hero step is over: the lobby comes next (UI-01-66), on its
                    // map list - the created hero is the hero step's, not a pick of a page.
                    if let Err(e) = self.open_free_game() {
                        self.note(format!("cannot open the free-game screen: {e}"));
                    }
                    return;
                }
                self.profile_campaign_start("character accepted");
                self.play_intro_then_load();
            }
            Some(CharOutcome::Back) => {
                self.stash_preview();
                self.creator = None;
                // Back to the screen that opened the creation screen: the free game's own screen
                // when its Create button opened it (UI-01-66), the campaign's pre-game screen
                // when it is up (UI-01-21), else the start menu.
                if self.game_type == GameType::FreeGame && self.free_ui.is_some() {
                    if let Err(e) = self.open_free_game() {
                        self.note(format!("cannot open the free-game screen: {e}"));
                    }
                } else if self.pregame_up {
                    self.enter(Phase::PreGame);
                } else if let Err(e) = self.open_menu() {
                    self.note(format!("cannot reopen the menu: {e}"));
                    self.exit = true;
                }
            }
            None => {}
        }
    }

    /// The creation screen's pointer: move, press or release at the cursor. One route through the
    /// screen's tree (UI-TREE-14): a move damages nothing (no hover skin), a press or a release
    /// the buttons whose skin changes, and an action the few nodes it changes (a stat raised, an
    /// ability picked); the picture repaints exactly those (perf2-r39, regress-r50).
    pub(super) fn creator_pointer(&mut self, viewport: (u32, u32), pressed: Option<bool>) {
        let view = Viewport::new(viewport.0.max(1), viewport.1.max(1));
        let at = view.to_canvas(self.cursor.0 as i32, self.cursor.1 as i32);
        let (x, y) = at.unwrap_or((-1, -1));
        let mut outcome = None;
        if let Some(ui) = self.creator.as_mut() {
            match pressed {
                None => ui.screen.pointer_move(x, y),
                Some(true) => ui.screen.pointer_down(x, y),
                Some(false) => outcome = ui.screen.pointer_up(x, y),
            }
        }
        self.creation_outcome(outcome);
    }

    /// Keys and text typed on the creation screen.
    pub(super) fn creator_event(&mut self, event: LiveEvent) {
        let mut outcome = None;
        if let Some(ui) = self.creator.as_mut() {
            // A typed letter changes the name field: the tree repaints that node only (a whole
            // 4K repaint per key was seconds per letter, regress-r50).
            match event {
                LiveEvent::Text(c) => ui.screen.text(c),
                LiveEvent::Key {
                    key: LiveKey::Backspace,
                    pressed: true,
                } => ui.screen.backspace(),
                LiveEvent::Key {
                    key: LiveKey::Enter,
                    pressed: true,
                } => outcome = ui.screen.enter(),
                LiveEvent::Key {
                    key: LiveKey::Escape,
                    pressed: true,
                } => outcome = Some(CharOutcome::Back),
                _ => return,
            }
        }
        self.creation_outcome(outcome);
    }

    /// The creation screen's hint bar (`<>HintExtPreLoad`, UI-01-21): the extended tooltip of the
    /// control under the pointer, empty while nothing is hovered (the probe `creator.hint`).
    pub(crate) fn creator_hint(&self) -> String {
        self.creator
            .as_ref()
            .map_or_else(String::new, |ui| ui.screen.hover_hint().to_string())
    }

    /// The hint bar of the menu page that is up (character screen, free game and LAN pages,
    /// creation) and the options window's tooltip: the text and its chunk-2059 ids, `[0xc0]`.
    pub(crate) fn hint_probe(&self) -> (String, String) {
        let pregame = self.pregame.as_ref().filter(|_| self.pregame_up);
        let text = if let Some((tip, _)) = self.options_window().and_then(|w| w.hover_tip()) {
            tip.body
        } else if let Some(ui) = self.free_ui.as_ref() {
            ui.panel.hover_hint().to_string()
        } else if self.creator.is_some() {
            self.creator_hint()
        } else {
            pregame.map_or_else(String::new, |ui| ui.screen.hover_hint().to_string())
        };
        let ids = self
            .boot
            .as_ref()
            .map_or_else(String::new, |b| id_list(&b.strings.ext_ids_in(&text)));
        (text, ids)
    }
}

/// Tooltip ids as a scenario asks for them: `expect tip.ids contains "[0xaa]"`.
pub(crate) fn id_list(ids: &[u16]) -> String {
    ids.iter().map(|id| format!("[{id:#x}]")).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The face close-up is the figure drawn larger and cropped to its head and shoulders: the
    /// window is centred across and starts just above the figure's top (PLAY-01-20).
    #[test]
    fn the_face_crop_keeps_the_head_and_shoulders() {
        let (bw, bh) = (400u32, 400u32);
        let mut rgba8 = Vec::new();
        for row in 0..bh {
            for col in 0..bw {
                rgba8.extend_from_slice(&[row as u8, (col % 256) as u8, 0, 255]);
            }
        }
        let big = sf_render::gpu::Frame {
            width: bw,
            height: bh,
            rgba8,
        };
        let crop = face_crop(&big, 100, 100);
        assert_eq!((crop.width, crop.height), (100, 100));
        // 4 % of 400 rows above the figure, less 8 % of the 100-row window: row 8; centred: col 150.
        assert_eq!(crop.rgba8.get(..2), Some(&[8u8, 150][..]));
        // The zoom never passes the largest side the renderer is asked for.
        assert_eq!(face_zoom(328, 313), FACE_ZOOM);
        assert!(face_zoom(1500, 1400) * 1500 <= FACE_MAX_SIDE);
    }

    /// Y1 (pt-bow3): the Face button shows the head arrows **and** the face close-up on the
    /// predefined panel too. The engine's display flag is the Body/Face state; the predefined
    /// panel draws its figure with the create panel's Face flag (PLAY-01-20, -21), so the mode
    /// is no condition. Before, the shell required `Mode::Create` and the panel kept the whole
    /// figure while the arrows were drawn.
    #[test]
    fn the_face_button_closes_up_on_the_predefined_panel_too() {
        let dir = |name: &str| {
            std::env::var_os(name)
                .filter(|v| !v.is_empty())
                .map(std::path::PathBuf::from)
                .filter(|p| p.is_dir())
        };
        let (Some(install), Some(corpus)) = (dir("SPELLFORCE_INSTALL"), dir("SPELLFORCE_CORPUS"))
        else {
            return;
        };
        let db = match sf_data::Database::load(&install.join("data").join("GameData.cff")) {
            Ok(db) => db,
            Err(_) => return,
        };
        let strings = sf_ui::text::UiStrings::from_database(&db, sf_ui::text::LANGUAGE_ENGLISH);
        let abilities = sf_ui::AbilityNames::from_database(&db, sf_ui::text::LANGUAGE_ENGLISH);
        let mut loader = sf_ui::AssetLoader::new(sf_ui::DirSource::new(&corpus));
        let Ok(mut screen) = sf_ui::CharCreate::new(
            &mut loader,
            &strings,
            abilities,
            sf_ui::AddOns::detect(&install),
            40,
            Vec::new(),
            sf_ui::Campaign::BreathOfWinter,
        ) else {
            return;
        };
        assert!(
            !preview_face_close_up(&screen),
            "Body is chosen at the start: the whole figure"
        );
        screen.act(sf_ui::CharAction::Face);
        assert!(preview_face_close_up(&screen), "Face on the create panel");
        screen.act(sf_ui::CharAction::Body);
        assert!(!preview_face_close_up(&screen));
        // The predefined panel: the same Body/Face state drives the close-up.
        screen.set_predefined(Vec::new());
        assert_eq!(screen.mode(), sf_ui::charcreate::Mode::Predefined);
        screen.act(sf_ui::CharAction::Face);
        assert!(
            preview_face_close_up(&screen),
            "Face on the predefined panel shows the close-up (pt-bow3 Y1)"
        );
        screen.act(sf_ui::CharAction::Body);
        assert!(
            !preview_face_close_up(&screen),
            "Body shows the whole figure on the predefined panel"
        );
    }
}
