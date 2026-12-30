// SPDX-License-Identifier: GPL-3.0-or-later
//! The HUD cache: the zone keys, the paint context and the self-check types.

use super::*;

/// A figure's weapon rows for its tooltip: one per weapon block, labelled by hand when it
/// carries two (COMBAT-01-13).
pub(super) fn attacks_of(world: &World, f: &sf_game::Figure) -> Vec<sf_ui::hud::AttackFacts> {
    use sf_game::ranged::Hand;
    world
        .weapon_rows(f)
        .into_iter()
        .map(|r| sf_ui::hud::AttackFacts {
            label: match r.hand {
                Hand::Only => None,
                Hand::Right => Some(0x12c1),
                Hand::Left => Some(0x12c0),
            },
            min: i32::from(r.min_damage),
            max: i32::from(r.max_damage),
            cycle_ticks: i32::try_from(r.cycle_ticks).unwrap_or(i32::MAX),
            range_min: i32::from(r.min_range),
            range_max: i32::from(r.max_range),
        })
        .collect()
}

/// An RTS panel that differs with `n`, for the sweep: a titled building (the band A1 draws at the
/// bottom of the detail window), a monument window with a queue and its production bar (A2, and
/// A6's queue faces), and command slots whose action payload and rendered faces change (A6: the
/// race and rune of a claim place, a hero place's claim state, a worker cue, a hero's face).
pub(super) fn sweep_rts_view(n: u32) -> sf_ui::rtspanel::RtsView {
    use sf_ui::rtspanel::{ActionIcon, MonumentPanel, QueueEntry, RtsAction, RtsButton, RtsView};
    // A face the panel draws: the sweep has no renderer, so a flat fill of the button's size
    // stands in for a hero's picture - what matters is that its pixels change with `n`.
    let face = |shade: u32, size: u32| -> Option<sf_render::hud::Surface> {
        let mut pic = sf_render::hud::Surface::new(size, size).ok()?;
        let shade = u8::try_from(shade % 256).unwrap_or(0);
        pic.fill([shade, 255 - shade, shade / 2, 255]);
        Some(pic)
    };
    let buttons = (0..usize::try_from(n % 5 + 1).unwrap_or(1))
        .map(|i| RtsButton {
            portrait: face(n.saturating_mul(7).saturating_add(i as u32), 24),
            icon: None,
            action_icon: Some(match (n + i as u32) % 3 {
                0 => ActionIcon::ClaimRune {
                    race: u8::try_from(n % 6 + 1).unwrap_or(1),
                    rune: n.is_multiple_of(2),
                    possible: n.is_multiple_of(5),
                },
                1 => ActionIcon::ClaimHeroRune {
                    rune: n % 4 < 2,
                    possible: n.is_multiple_of(5),
                },
                _ => ActionIcon::WorkerCue(u8::try_from(n % 6 + 1).unwrap_or(1)),
            }),
            caption: format!("{i}"),
            tip: String::new(),
            alerts: Vec::new(),
            enabled: i % 2 == 0,
            ext: None,
            count: Some(u16::try_from(n).unwrap_or(0)),
            action: RtsAction::QueueWorker,
        })
        .collect();
    let monument = (n % 3 == 1).then(|| MonumentPanel {
        kind: format!("Sweep monument {n}"),
        civilians: Some((u16::try_from(n % 20).unwrap_or(0), 30)),
        army: Some((u16::try_from(n % 10).unwrap_or(0), 20)),
        power: n % 100,
        queue: (0..=n % 3)
            .map(|i| QueueEntry {
                icon: None,
                name: format!("Sweep item {i}"),
                level: u8::try_from(i).unwrap_or(0),
                portrait: face(n.saturating_mul(11).saturating_add(i), 24),
                cue: n
                    .is_multiple_of(2)
                    .then(|| u8::try_from(n % 6 + 1).unwrap_or(1)),
            })
            .collect(),
        progress: u8::try_from(n * 7 % 100).unwrap_or(0),
        race: Some(u8::try_from(n % 4).unwrap_or(0) + 1),
        monument_race: None,
    });
    RtsView {
        building: None,
        building_kind: None,
        building_rev: 0,
        picture: None,
        level_word: String::new(),
        worker_row: None,
        title: format!("Sweep monument {n}"),
        lines: vec![format!("Queue {n}")],
        progress: u8::try_from(n * 7 % 100).ok(),
        buttons,
        monument,
    }
}

/// What [`GameUi::sweep_hud`] found.
pub struct HudSweep {
    pub frames: u32,
    /// Pixels where a partial repaint differed from a full one (always 0 when they are right).
    pub mismatches: u64,
    pub stages: Vec<SweepStage>,
    /// Frames of the sweep on which the quest book showed the text of a step under the pointer.
    pub quest_hover_frames: u32,
}

/// The cost of the frames of one stage of a sweep.
pub struct SweepStage {
    pub name: &'static str,
    pub frames: u32,
    pub(super) total_ms: f64,
    pub worst_ms: f64,
}

impl SweepStage {
    pub(super) fn new(name: &'static str) -> Self {
        Self {
            name,
            frames: 0,
            total_ms: 0.0,
            worst_ms: 0.0,
        }
    }

    pub(super) fn add(&mut self, ms: f64) {
        self.frames += 1;
        self.total_ms += ms;
        self.worst_ms = self.worst_ms.max(ms);
    }

    /// The mean frame time in milliseconds.
    pub fn mean_ms(&self) -> f64 {
        self.total_ms / f64::from(self.frames.max(1))
    }
}

/// The panel backgrounds painted on an empty surface, for a window size and dialog mode.
pub(super) struct Backdrop {
    pub(super) size: (u32, u32),
    pub(super) dialog: bool,
    pub(super) surface: Surface,
}

/// What a painting pass reads besides the UI itself.
#[derive(Clone, Copy)]
pub(super) struct PaintCtx<'a> {
    pub(super) state: &'a HudState,
    pub(super) view: &'a DialogView,
    pub(super) hover: Option<usize>,
    pub(super) char_view: Option<&'a CharView>,
    pub(super) loot: &'a [u16],
    /// The world's tick: the cutscene's slide and its subtitle's clock are the screen's
    /// ([`crate::cutscene::CutsceneScreen`]).
    pub(super) tick: u64,
    /// The world a shown tooltip's live numbers come from (a plan's counts, swarm and
    /// met/unmet colours), and the local player's avatar figure for its stock side.
    pub(super) world: Option<&'a World>,
    pub(super) hero: u16,
}

/// How a painting pass goes about it.
#[derive(Clone, Copy)]
pub(super) struct PaintMode {
    /// Copy the kept panel backgrounds instead of sampling the art.
    pub(super) use_backdrop: bool,
}

impl PaintMode {
    pub(super) const PARTIAL: PaintMode = PaintMode { use_backdrop: true };
}

/// What a painting pass reports: the tooltip's box.
#[derive(Default)]
pub(super) struct PaintOut {
    pub(super) tip: Option<Rect>,
}

/// What the minimap shows: the camera cell, the hero's cell, the fog revision and the day step,
/// with hashes of the dots and the alerts (no copy of either list per frame).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct MapKey {
    pub(super) camera: Option<sf_ui::CameraMark>,
    pub(super) hero_cell: Option<(u16, u16)>,
    pub(super) fog: u64,
    pub(super) day: u16,
    pub(super) dots: u64,
    pub(super) alerts: u64,
    /// The map's own picture (`Hud::minimap_rev`): a new map picture repaints the zone, not the
    /// HUD (O5-43).
    pub(super) picture: u64,
}

/// What each zone of the HUD shows, to tell which changed. The clock follows the day in steps.
#[derive(Clone, Debug, PartialEq)]
pub(super) struct ZoneKeys {
    pub(super) day: u16,
    pub(super) life: (i32, i32),
    pub(super) mana: (i32, i32),
    /// The avatar's own life and mana: the bars over the avatar portrait read these, not the
    /// detail view's.
    pub(super) avatar_life: (i32, i32),
    pub(super) avatar_mana: (i32, i32),
    pub(super) xp: Option<(u32, u32)>,
    /// The minimap: the view mark, the hero's dot, what the fog uncovered, the day's veil, the
    /// other figures' dots and the alert rings.
    pub(super) map: MapKey,
    /// A hash of the notice's words.
    pub(super) notice: u64,
    /// The info text's box (UI-01-361).
    pub(super) info: u64,
    /// The seven resource amounts of the top bar.
    pub(super) resources: [u64; 7],
    /// The RTS panel's title line.
    pub(super) rts_title: u64,
    /// The RTS panel's state lines (a building's construction percent, the queue note).
    pub(super) rts_lines: u64,
    /// The construction progress bar under them.
    pub(super) rts_bar: u64,
    /// The monument window in the detail view (its art and queue).
    pub(super) rts_monument: u64,
    /// The monument's production progress bar.
    pub(super) rts_queue_bar: u64,
    /// What a selected building's detail window shows besides its name and lines: its picture
    /// (the plan tile, the rendered portrait) and its worker slots with how many are filled
    /// (UI-01-105). A worker taking a place changed none of the other keys, and the slots kept
    /// the count they were painted with (REGRESS hudreg19).
    pub(super) rts_detail: u64,
    /// One key per command button: a change repaints that slot alone.
    pub(super) rts_buttons: [u64; sf_ui::hud::COMMAND_COUNT],
    /// One key per command slot: its icon, enabled state and recast (the sweep and its count).
    pub(super) spells: [u64; sf_ui::hud::COMMAND_COUNT],
    /// The command row's icon art revision (a new spell icon repaints the command row).
    pub(super) spell_art: u64,
    /// A hash of the multi-selection's cells (life, count, activity).
    pub(super) multi: u64,
    /// What the status icons' time-left bars and seconds show (UI-01-81b; 0 while off).
    pub(super) status: u64,
    /// The game menu/options picture, while it is up.
    pub(super) menu: Option<u64>,
    /// The bust pictures finished so far (the animated portraits).
    pub(super) pics: u64,
    /// The avatar button's picture changes (a subset of `pics`).
    pub(super) avatar_pic: u64,
    /// The race quick-access buttons: each shown slot's race and its two counts. A slot that
    /// appears or goes away repaints the row of buttons; a count that moves repaints the slot's
    /// two labels alone (perf23: the faces were re-cut and re-sampled for two digits).
    pub(super) worker_slots: [Option<sf_ui::hud::WorkerSlot>; sf_ui::hud::WORKER_SLOTS],
    /// The command strip's state (H10/H11): its five icons sit above the detail window.
    pub(super) strip: u64,
    /// A press the panel shows while the button is held (an RTS button, a build menu entry, a
    /// portrait): the pressed face and its release repaint the panel, not the picture (O5-43).
    pub(super) press: u64,
    /// A dialog runs. Entering or leaving one takes away (gives back) the bottom panel, the quick
    /// spell bar and the strip, and puts the npc's square in the minimap's place.
    pub(super) dialog_on: bool,
    /// What the running dialog says: its line, its answers, its speaker and the answer the
    /// pointer is over. A turn repaints the dialog's part of the bottom panel (O5-43).
    pub(super) dialog: u64,
}

/// The keys of the HUD's parts that do not come from the world's state: the map's picture, the
/// command strip, the presses the panel shows and the running dialog.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(super) struct ZoneInput {
    pub(super) minimap_picture: u64,
    pub(super) strip: u64,
    pub(super) press: u64,
    pub(super) dialog: Option<u64>,
}

/// A hash of anything the HUD shows; collisions are as unlikely as a picture hash's.
pub(super) fn hash_of<T: std::hash::Hash + ?Sized>(value: &T) -> u64 {
    use std::hash::Hasher;
    let mut hasher = std::collections::hash_map::DefaultHasher::new();
    value.hash(&mut hasher);
    hasher.finish()
}

impl ZoneKeys {
    pub(super) fn of(
        state: &HudState,
        fog_rev: u64,
        rts: &sf_ui::rtspanel::RtsView,
        spells: [u64; sf_ui::hud::COMMAND_COUNT],
        spell_art: u64,
        menu: Option<u64>,
        (pics, avatar_pic, input): (u64, u64, ZoneInput),
    ) -> ZoneKeys {
        let (rts_title, rts_lines, rts_bar, rts_monument, rts_queue_bar, rts_buttons) =
            rts_keys(rts);
        ZoneKeys {
            day: state.day_fraction >> 7,
            life: state.life,
            mana: state.mana,
            avatar_life: state.avatar_life,
            avatar_mana: state.avatar_mana,
            // The experience bar is the avatar's alone (HERO-01-11): a figure that earns none -
            // a monument, a unit - takes the bar away while its `xp` value may not even change,
            // so the key carries the visibility too (the frame's right end lies outside the
            // detail zone and stayed in the kept picture).
            xp: if state.unit_selected { None } else { state.xp },
            map: MapKey {
                camera: state.camera,
                hero_cell: state.hero_cell,
                fog: fog_rev,
                day: state.day_fraction >> 7,
                dots: hash_of(&state.dots),
                alerts: hash_of(&state.alerts),
                picture: input.minimap_picture,
            },
            notice: hash_of(state.notice.as_str()),
            info: hash_of(&state.info),
            resources: std::array::from_fn(|i| {
                u64::from(state.resources.get(i).copied().unwrap_or(0))
                    | state
                        .resources_dark
                        .map_or(0, |d| (u64::from(d.get(i).copied().unwrap_or(0)) + 1) << 32)
            }),
            rts_title,
            rts_lines,
            rts_bar,
            rts_monument,
            rts_queue_bar,
            rts_detail: rts_detail_key(rts),
            rts_buttons,
            spells,
            spell_art,
            multi: hash_of(state.multi.as_slice()) ^ (u64::from(state.multi_overflow) << 63),
            status: status_key(state),
            menu,
            pics,
            avatar_pic,
            worker_slots: state.worker_slots,
            strip: input.strip,
            press: input.press,
            dialog_on: input.dialog.is_some(),
            dialog: input.dialog.unwrap_or(0),
        }
    }
}

/// What the status icons' clocks show (the bar's width and the seconds), so a clock that ticks
/// without a visible change repaints nothing; 0 without clocks (the extended icons off).
fn status_key(state: &HudState) -> u64 {
    if state.buff_clocks.is_empty() && state.debuff_clocks.is_empty() {
        return 0;
    }
    let shown = |c: &Option<sf_ui::hud::EffectClock>| c.map(sf_ui::hud::EffectClock::shown);
    let all: Vec<_> = state
        .buff_clocks
        .iter()
        .chain(&state.debuff_clocks)
        .map(shown)
        .collect();
    hash_of(&(state.buff_clocks.len(), all))
}

/// What a building's detail window shows that no other RTS key carries: the plan tile, the
/// rendered portrait (by the producer's revision: the panel keeps one picture until the building
/// changes; the `Arc`'s address is not an identity, a later render of the same kind can get it
/// back, B1) and the worker slots with the places shown and filled.
fn rts_detail_key(view: &sf_ui::rtspanel::RtsView) -> u64 {
    hash_of(&(
        view.picture,
        view.building_kind,
        view.building.as_ref().map(|b| (b.width(), b.height())),
        view.building_rev,
        view.worker_row.map(|r| (r.race, r.max, r.assigned)),
    ))
}

/// A rendered face as a panel's key sees it: whether there is one, its size and a hash of its
/// pixels. A hero monument's face arrives after the panel was keyed and the entry's picture is
/// the only thing that changes then (A6); the producer keeps each face, so the walk is over the
/// few kilobytes of one button, not a per-frame render.
fn picture_key(picture: Option<&sf_render::hud::Surface>) -> (bool, u32, u32, u64) {
    match picture {
        Some(surface) => (
            true,
            surface.width(),
            surface.height(),
            hash_of(surface.rgba8()),
        ),
        None => (false, 0, 0, 0),
    }
}

/// What the RTS panel's parts show now: its title, its state lines, the two progress bars, the
/// monument window and one key per command button (only what is drawn, so a tooltip's hints do
/// not repaint the panel).
fn rts_keys(
    view: &sf_ui::rtspanel::RtsView,
) -> (u64, u64, u64, u64, u64, [u64; sf_ui::hud::COMMAND_COUNT]) {
    use std::hash::{Hash, Hasher};
    let title = hash_of(view.title.as_str());
    let lines = hash_of(view.lines.as_slice());
    let bar = hash_of(&view.progress);
    let mut monument = std::collections::hash_map::DefaultHasher::new();
    let mut queue_bar = 0u64;
    if let Some(m) = &view.monument {
        (&m.kind, m.civilians, m.army, m.power, m.race).hash(&mut monument);
        m.queue.len().hash(&mut monument);
        for entry in &m.queue {
            (
                entry.icon,
                entry.name.as_str(),
                entry.level,
                entry.cue,
                picture_key(entry.portrait.as_ref()),
            )
                .hash(&mut monument);
        }
        queue_bar = hash_of(&m.progress);
    }
    let buttons = std::array::from_fn(|i| {
        view.buttons.get(i).map_or(0, |b| {
            hash_of(&(
                b.icon,
                // The payload is the drawn picture (`ClaimRune`'s race and rune, the hero
                // place's claim state, `WorkerCue`'s race, an upgrade's id): hashing its kind
                // alone kept the old art (A6).
                b.action_icon,
                std::mem::discriminant(&b.action),
                b.caption.as_str(),
                b.enabled,
                b.count,
                picture_key(b.portrait.as_ref()),
            ))
        })
    });
    (title, lines, bar, monument.finish(), queue_bar, buttons)
}

/// The part of the build menu's look that follows the pointer (PERF-01-R27-perf207-8). It is no
/// part of the windows' key: each of these repaints the few boxes it is drawn in, not the menu.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(super) struct BuildPointer {
    /// The plan under the pointer: the footer names it.
    pub(super) plan: Option<usize>,
    /// The plan whose button wears its pressed face (held down, the pointer still on it).
    pub(super) pressed: Option<usize>,
    /// The queue place under the pointer: its white frame, and the footer names it.
    pub(super) place: Option<usize>,
    /// The global build menu button is under the pointer, and held down.
    pub(super) button: (bool, bool),
}

/// The HUD picture kept between frames, what it was painted from, and what changed in it.
pub(super) struct HudCache {
    pub(super) viewport: (u32, u32),
    /// Hash of everything that repaints the whole picture ([`GameUi::full_key`]).
    pub(super) key: u64,
    /// Hash of what the windows show ([GameUi::windows_key], UI-TREE-17): a change repaints the
    /// windows' rectangles, not the whole picture.
    pub(super) windows: u64,
    /// The rectangles the windows covered when the picture was painted (surface pixels).
    pub(super) windows_at: Vec<Rect>,
    /// What the pointer did to the build menu and its button when the picture was painted.
    pub(super) build_pointer: BuildPointer,
    pub(super) zones: ZoneKeys,
    pub(super) pointer: Option<(i32, i32)>,
    /// The quest step whose text the window showed for the pointer.
    pub(super) window_hover: Option<u32>,
    /// Which controls were hovered and pressed, and where they are (canvas pixels).
    pub(super) interaction: [Option<usize>; 5],
    pub(super) hot: [Option<sf_ui::hud::Area>; 5],
    /// The tooltip's box and the windows' extent as last painted (surface pixels).
    pub(super) tip: Option<Rect>,
    /// What that tooltip said, to repaint it when its words change under a still pointer.
    pub(super) tip_content: Option<sf_ui::Tip>,
    /// The drawn cursor's rectangle and kind (UI-01-35): what a pointer move repaints.
    pub(super) cursor: Option<Rect>,
    pub(super) cursor_kind: Option<sf_ui::GameCursor>,
    /// The band the titled detail view drew its title, lines and construction bar in when the
    /// picture was painted ([`sf_ui::rtspanel::RtsView::detail_band`]): a change repaints where
    /// the rows were as well as where they are (A1). `None` without a titled view.
    pub(super) detail_band: Option<sf_ui::rtspanel::DetailBand>,
    pub(super) frame: Arc<Frame>,
    /// The picture the window does not hold (the one from before the last frame): a paint takes
    /// its pixels and brings it up to date from [`HudCache::changes`] by copying only the
    /// rectangles painted since its revision, instead of copying the whole picture
    /// (PERF-01-72, O5-43). Empty until a second picture exists.
    pub(super) spare: Arc<Frame>,
    /// The revision [`HudCache::spare`] shows.
    pub(super) spare_rev: u64,
    pub(super) rev: u64,
    pub(super) base_rev: u64,
    pub(super) changes: Vec<(u64, Rect)>,
    /// The minimap zone's static base, kept while only its moving parts change.
    pub(super) minimap_base: Option<super::hud_minimap::MinimapBase>,
    /// The box the camera's view mark covered in the last zone repaint (perf-r48): a repaint that
    /// only moves the mark is clipped to the union of this box and the new one.
    pub(super) minimap_mark: Option<Rect>,
    /// What the selection showed when the picture was painted ([`GameUi::sel_key`]); a change
    /// repaints the selection's zones, not the whole picture (PERF-01-70).
    pub(super) sel: u64,
    /// Boxes a change outside the zone keys left to repaint on the next frame (a control group
    /// or hero button changed; PERF-01-70).
    pub(super) pending: Vec<Rect>,
    /// While a cutscene runs: what its screen showed when the picture was painted (a hash of its
    /// key: the bars' height and the subtitle's line, and the portrait picture's revision) and the
    /// boxes it painted (surface pixels). The next line, slide step or portrait step repaints
    /// only what those cover, old and new ([`GameUi::cutscene_layer`]); `None` while the HUD is
    /// the picture.
    pub(super) cutscene: Option<(u64, u64, Vec<Rect>)>,
}

/// What the HUD's repaints did since the process began (the scenario probe `hud.repaints`, always
/// kept - a handful of counters, no clock): the frames the HUD layer was asked for, the pictures
/// it painted whole, the frames where nothing changed, the partial repaints and, for each zone,
/// how many repaints it was part of, plus how often the minimap's static base was made again
/// and how many frames repainted the minimap zone.
#[derive(Clone, Debug, Default)]
pub struct RepaintStats {
    pub frames: u64,
    pub full: u64,
    pub unchanged: u64,
    pub partial: u64,
    pub minimap_zone: u64,
    pub minimap_bases: u64,
    pub zones: std::collections::BTreeMap<&'static str, u64>,
}

static REPAINTS: std::sync::Mutex<Option<RepaintStats>> = std::sync::Mutex::new(None);

/// Count into the HUD repaint statistics.
pub(super) fn count_repaint(f: impl FnOnce(&mut RepaintStats)) {
    if let Ok(mut s) = REPAINTS.lock() {
        f(s.get_or_insert_with(RepaintStats::default));
    }
}

/// The HUD repaint statistics so far.
pub fn repaint_stats() -> RepaintStats {
    REPAINTS
        .lock()
        .ok()
        .and_then(|s| s.clone())
        .unwrap_or_default()
}

/// A selection key no figure's hash gives: the selection changed in a way the key does not see
/// (a bust replaced under the same slot), repaint its zones.
pub(super) const SEL_STALE: u64 = u64::MAX;

impl HudCache {
    /// A copy that shares the picture (the pixels are copied when either side next paints):
    /// what the HUD showed when the game menu opened. The minimap's base and mark are not
    /// kept; the first minimap repaint after a restore makes them again. `pending` is the
    /// caller's: the boxes the frame the menu opened still owes are handed back with the
    /// picture they belong to (A9).
    pub(super) fn snapshot(&self, pending: Vec<Rect>) -> HudCache {
        HudCache {
            viewport: self.viewport,
            key: self.key,
            windows: self.windows,
            windows_at: self.windows_at.clone(),
            build_pointer: self.build_pointer,
            zones: self.zones.clone(),
            pointer: self.pointer,
            window_hover: self.window_hover,
            interaction: self.interaction,
            hot: self.hot,
            tip: self.tip,
            tip_content: self.tip_content.clone(),
            cursor: self.cursor,
            cursor_kind: self.cursor_kind,
            detail_band: self.detail_band,
            frame: Arc::clone(&self.frame),
            spare: Arc::new(Frame {
                width: 0,
                height: 0,
                rgba8: Vec::new(),
            }),
            spare_rev: 0,
            rev: self.rev,
            base_rev: self.base_rev,
            changes: Vec::new(),
            minimap_base: None,
            minimap_mark: None,
            sel: self.sel,
            pending,
            cutscene: self.cutscene.clone(),
        }
    }

    pub(super) fn layer(&self) -> HudLayer {
        HudLayer {
            rev: self.rev,
            base_rev: self.base_rev,
            frame: Arc::clone(&self.frame),
            changes: self.changes.clone(),
        }
    }

    /// Keep the list of changes short: older revisions are given up (a window that is behind
    /// them uploads the whole picture).
    pub(super) fn trim_changes(&mut self) {
        const KEPT: usize = 64;
        if self.changes.len() > KEPT {
            let cut = self.changes.len() - KEPT;
            if let Some((rev, _)) = self.changes.get(cut - 1) {
                self.base_rev = self.base_rev.max(*rev);
            }
            self.changes.drain(..cut);
        }
    }
}

/// The surface a frame paints its damage on.
pub(super) enum WorkSurface {
    /// The pixels of [`HudCache::frame`], taken out of the shared picture (copies the picture
    /// when the window still holds it).
    Kept(Surface),
    /// The spare picture, brought up to date with the kept one: no whole-picture copy.
    Spare(Surface),
}

impl WorkSurface {
    pub(super) fn into_surface(self) -> Surface {
        match self {
            WorkSurface::Kept(surface) | WorkSurface::Spare(surface) => surface,
        }
    }

    pub(super) fn is_spare(&self) -> bool {
        matches!(self, WorkSurface::Spare(_))
    }
}

/// The surface to paint this frame's damage on: the spare picture when the window (or a
/// snapshot, a capture) does not hold it, brought up to date by copying the rectangles painted
/// since its revision - a few rows, where the whole picture is 8 MB at 1080p and 33 MB at 4K.
/// Otherwise the kept picture, copied as before.
pub(super) fn work_surface(cache: &mut HudCache) -> Option<WorkSurface> {
    let usable = cache.spare.width == cache.frame.width
        && cache.spare.height == cache.frame.height
        && cache.spare.width > 0
        && cache.spare_rev >= cache.base_rev
        && cache.spare_rev <= cache.rev
        && Arc::strong_count(&cache.spare) == 1;
    if !usable {
        return take_surface(&mut cache.frame).map(WorkSurface::Kept);
    }
    let empty = Frame {
        width: 0,
        height: 0,
        rgba8: Vec::new(),
    };
    let mut spare = std::mem::replace(&mut cache.spare, Arc::new(empty));
    let into = Arc::make_mut(&mut spare);
    if into.rgba8.len() != cache.frame.rgba8.len() {
        return take_surface(&mut cache.frame).map(WorkSurface::Kept);
    }
    let width = cache.frame.width as usize;
    for (rev, rect) in &cache.changes {
        if *rev <= cache.spare_rev {
            continue;
        }
        copy_rect(&cache.frame.rgba8, &mut into.rgba8, width, *rect);
    }
    // The spare was the only holder of its pixels (checked above): take them without a copy.
    let frame = Arc::try_unwrap(spare).ok()?;
    Surface::from_frame(frame).ok().map(WorkSurface::Spare)
}

/// Copy one rectangle's rows from `src` to `dst` (both RGBA8 pictures of `width`).
pub(super) fn copy_rect(src: &[u8], dst: &mut [u8], width: usize, rect: Rect) {
    if width == 0 || rect.w == 0 {
        return;
    }
    let x = rect.x.max(0) as usize;
    let y0 = rect.y.max(0) as usize;
    let w = (rect.w as usize).min(width.saturating_sub(x));
    let rows = rect.h as usize;
    for row in y0..y0.saturating_add(rows) {
        let start = (row * width + x) * 4;
        let end = start + w * 4;
        if let (Some(from), Some(to)) = (src.get(start..end), dst.get_mut(start..end)) {
            to.copy_from_slice(from);
        }
    }
}

thread_local! {
    /// Whole-picture copies made on this thread because a frame's pixels were still held
    /// elsewhere (the counter the guard test reads: a painted frame must not copy the picture,
    /// PERF-01-72/O5-43). Painting happens on one thread; per thread so that tests running side
    /// by side count their own.
    static FRAME_COPIES: std::cell::Cell<u64> = const { std::cell::Cell::new(0) };
}

/// The whole-picture copies on this thread since it started (the guard test's counter).
#[cfg_attr(not(test), allow(dead_code))]
pub fn frame_copies() -> u64 {
    FRAME_COPIES.with(std::cell::Cell::get)
}

/// The surface over the pixels of a shared picture, taken out of it (copying only when the
/// window still holds the picture of an earlier frame).
pub(super) fn take_surface(frame: &mut Arc<Frame>) -> Option<Surface> {
    if Arc::strong_count(frame) > 1 {
        FRAME_COPIES.with(|c| c.set(c.get() + 1));
    }
    let frame = std::mem::replace(
        Arc::make_mut(frame),
        Frame {
            width: 0,
            height: 0,
            rgba8: Vec::new(),
        },
    );
    Surface::from_frame(frame).ok()
}

/// The rectangle of a canvas area on a surface stretched by `scale`, grown by `margin` canvas
/// pixels on every side.
pub(super) fn surface_rect(area: sf_ui::hud::Area, margin: i32, scale: UiScale) -> Rect {
    let (x, y, w, h) = sf_ui::hud::scaled_rect(area, scale);
    let (gx, gy) = (scale.x(margin).max(1), scale.y(margin).max(1));
    Rect::new(
        x - gx,
        y - gy,
        w + 2 * u32::try_from(gx).unwrap_or(1),
        h + 2 * u32::try_from(gy).unwrap_or(1),
    )
}

/// The pixels the HUD's self-checks found wrong since the process began, and the last pointer
/// sweep's own result: the smoke's `OPENFORCE_HUD_SWEEP` and the scenario fixture
/// `setup hud_sweep` run it, and `hud.sweep` reports what it found.
static LAST_SWEEP: std::sync::Mutex<Option<(u64, u32, u32)>> = std::sync::Mutex::new(None);

/// Keep a pointer sweep's result: the pixels that differed, the frames checked and how many of
/// them showed a quest step's text under the pointer.
pub(super) fn note_sweep(mismatches: u64, frames: u32, quest_hovers: u32) {
    if let Ok(mut last) = LAST_SWEEP.lock() {
        *last = Some((mismatches, frames, quest_hovers));
    }
}

/// The last pointer sweep's result, for the scenario probe (`hud.sweep`): `None` before one ran.
pub fn last_sweep() -> Option<(u64, u32, u32)> {
    LAST_SWEEP.lock().ok().and_then(|last| *last)
}

/// The rectangles with the ones that overlap or touch joined into their bounding boxes.
pub(super) fn merge_rects(mut rects: Vec<Rect>) -> Vec<Rect> {
    rects.retain(|r| !r.is_empty());
    let end = |r: &Rect| {
        (
            i64::from(r.x) + i64::from(r.w),
            i64::from(r.y) + i64::from(r.h),
        )
    };
    'again: loop {
        for i in 0..rects.len() {
            for j in i + 1..rects.len() {
                let (Some(&a), Some(&b)) = (rects.get(i), rects.get(j)) else {
                    continue;
                };
                let ((ax1, ay1), (bx1, by1)) = (end(&a), end(&b));
                if i64::from(a.x) <= bx1
                    && i64::from(b.x) <= ax1
                    && i64::from(a.y) <= by1
                    && i64::from(b.y) <= ay1
                {
                    let (x, y) = (a.x.min(b.x), a.y.min(b.y));
                    let (x1, y1) = (ax1.max(bx1), ay1.max(by1));
                    if let Some(slot) = rects.get_mut(i) {
                        *slot = Rect::new(
                            x,
                            y,
                            u32::try_from(x1 - i64::from(x)).unwrap_or(0),
                            u32::try_from(y1 - i64::from(y)).unwrap_or(0),
                        );
                    }
                    rects.swap_remove(j);
                    continue 'again;
                }
            }
        }
        return rects;
    }
}
