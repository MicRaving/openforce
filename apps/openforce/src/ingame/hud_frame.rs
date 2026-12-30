// SPDX-License-Identifier: GPL-3.0-or-later
//! Building the HUD frame: the zones, the damage rectangles, the fonts and the paint.

use super::*;

/// A partial repaint that paints this long says box by box where the time went (profile runs).
const SLOW_REPAINT_MS: f64 = 50.0;

impl GameUi {
    /// Draw the RTS panel over a canvas or window surface.
    pub(super) fn draw_rts(&self, p: &mut sf_ui::Paint) {
        let icons = self.window.as_ref().map(CharWindow::item_art);
        // A command button shows pressed while the pointer holds it down and is still over it.
        let held = |press: Option<usize>, over: Option<usize>| press.filter(|i| over == Some(*i));
        let over_rts = self.pointer.and_then(|(x, y)| self.rts_view.hit(x, y));
        self.rts_view.draw_pressed(
            p,
            icons,
            self.monument_art.as_ref(),
            held(self.rts_press, over_rts),
        );
        // The navigator of a worker's plan row of more than one page: the arrows to the turn
        // that is possible and the page number between them (UI-01-127; the art is the plans
        // page's arrows, the building window's own `_b_` variant is not loaded by this layer).
        if let (Some((back, on)), Some(art)) =
            (self.plan_pager_areas(), self.build_menu_art.as_ref())
        {
            let (page, pages) = (self.row_page(), self.plan_pages());
            for (at, face, show) in [
                (back, art.pager[0].as_ref(), page > 0),
                (on, art.pager[1].as_ref(), page + 1 < pages),
            ] {
                if let (true, Some(skin)) = (show, face) {
                    p.skin_in(skin, at);
                }
            }
            let mid = back.0 + 43;
            p.text(
                6,
                mid,
                back.1 + 15,
                &(page + 1).to_string(),
                [222, 186, 96],
                sf_ui::TextAlign::Centre,
            );
        }
        if let (Some(menu), Some(art)) = (self.build_menu.as_ref(), self.build_menu_art.as_ref()) {
            let hover = self.pointer.and_then(|(x, y)| menu.hit(x, y));
            menu.draw(
                p,
                icons,
                art,
                hover,
                held(self.build_press, hover),
                self.queue_slot_under_pointer(),
            );
        }
    }

    /// Draw the HUD (and the dialog window) onto a 1024 x 768 canvas: the HUD at canvas size, the
    /// windows over it. Captures and tests use it.
    pub fn draw_canvas(&mut self, canvas: &mut Surface, world: &World, hero: u16) {
        // During a cutscene the HUD is hidden and the letterbox shows (CUTSCENE-01-03), with the
        // speaker's portrait in its detail view (CUTSCENE-01-05b).
        if self.cutscene.is_some() {
            self.ensure_cutscene_pic(UiScale::IDENTITY);
            let portrait = self.cutscene_portrait_surface();
            if let Some(screen) = self.cutscene.as_ref() {
                screen.draw(canvas, &self.fonts, world.tick, portrait);
            }
            return;
        }
        let state = self.state(world, hero);
        let view = self.controller.view();
        let hover = self.view_hover(&view);
        self.hud
            .draw(canvas, &self.fonts, &state, Some((&view, hover)));
        if !self.hud.dialog_mode() {
            let mut paint = sf_ui::Paint::canvas(canvas, &self.fonts);
            self.draw_rts(&mut paint);
        }
        self.draw_windows(canvas, world, hero);
    }

    /// The HUD as a window-sized frame with premultiplied alpha, ready to lay over the 3D view
    /// (captures and tests; the window takes [`GameUi::hud_layer`], which shares the picture).
    pub fn frame(&mut self, viewport: (u32, u32), world: &World, hero: u16) -> Option<Frame> {
        // A capture shows the exact time of day and the step's bust pictures.
        self.settle_pics(UiScale::filling(viewport.0.max(1), viewport.1.max(1)));
        // The frame is one picture: the dialog is painted into it (the window's GPU layer is
        // not part of this path).
        let gpu = std::mem::replace(&mut self.menu_gpu, false);
        self.clear_cache();
        let frame = self
            .hud_layer_masked(viewport, world, hero, 0)
            .map(|layer| (*layer.frame).clone());
        self.menu_gpu = gpu;
        // The kept picture was drawn at the exact time; the window's own is stepped.
        self.clear_cache();
        frame
    }

    /// The HUD picture for the window, kept between frames: a change repaints only the zones it
    /// touches (the clock, the bars, the minimap, the notice, the control the pointer entered,
    /// the tooltip), and the layer says which rectangles those were so the window uploads them
    /// alone. Anything else a frame shows (a dialog, a window, a selection, the size) repaints
    /// the whole picture.
    ///
    /// A partial repaint replays the whole painting under a clip over a cleared zone, so it
    /// leaves exactly the pixels a full repaint would.
    pub fn hud_layer(
        &mut self,
        viewport: (u32, u32),
        world: &World,
        hero: u16,
    ) -> Option<HudLayer> {
        // The clock and the minimap veil follow the day in steps (28 ticks); the picture is a
        // function of the step, so a repaint of any part agrees with the rest.
        self.hud_layer_masked(viewport, world, hero, DAY_STEP_MASK)
    }

    /// [`GameUi::hud_layer`] drawing the day fraction without its low `day_mask` bits.
    pub(super) fn hud_layer_masked(
        &mut self,
        viewport: (u32, u32),
        world: &World,
        hero: u16,
        day_mask: u16,
    ) -> Option<HudLayer> {
        let started = std::time::Instant::now();
        super::hud_cache::count_repaint(|s| s.frames += 1);
        let viewport = (viewport.0.max(1), viewport.1.max(1));
        self.hud.fit_small_pictures(viewport);
        self.ensure_plan_facts(world);
        self.prewarm_menu_once(viewport);
        let prewarm_ms = started.elapsed().as_secs_f64() * 1000.0;
        // Finished bust pictures arrive, the next animation step is asked for (off the frame).
        self.pump_pics(UiScale::filling(viewport.0, viewport.1));
        let pump_ms = started.elapsed().as_secs_f64() * 1000.0 - prewarm_ms;
        // The inventory window's frame paints once per size (a world-load frame, not the
        // window's opening frame).
        if let Some(w) = self.window.as_ref() {
            w.warm_frame(viewport.0, viewport.1);
        }
        // ...and the whole window once per size while it is closed, so the press that opens it
        // does not scale every item picture on its own frame (O5-5).
        if !self.inventory_open && self.inv_paint_warm != Some(viewport) {
            let view = self.char_view(world, hero);
            if let Some(w) = self.window.as_ref() {
                w.warm_paint(viewport.0, viewport.1, &view, &self.quest_data);
            }
            self.inv_paint_warm = Some(viewport);
        }
        // A building or monument the RTS view shows covers the detail view: its hover tooltip is
        // not the selected figure's (the avatar's facts showed over a building's worker slots).
        self.hud.set_detail_object(
            self.rts_view.building_kind.is_some() || self.rts_view.monument.is_some(),
        );
        crate::perf_probe::lap("hl_pre");
        let mut state = self.state(world, hero);
        crate::perf_probe::lap("hl_state");
        state.day_fraction &= !day_mask;
        let view = self.controller.view();
        let hover = self.view_hover(&view);
        let char_view = self.inventory_open.then(|| self.char_view(world, hero));
        let loot = self.loot_items(world);
        let ctx = PaintCtx {
            state: &state,
            view: &view,
            hover,
            char_view: char_view.as_ref(),
            loot: &loot,
            tick: world.tick,
            world: Some(world),
            hero,
        };
        let key = self.full_key(viewport, &ctx);
        let wkey = self.windows_key(&ctx);
        let zones = ZoneKeys::of(
            &state,
            self.fog_rev,
            &self.rts_view,
            self.hud.spell_slot_keys(),
            self.hud.spell_art_rev(),
            self.menu_key(),
            (self.pics_rev, self.avatar_rev, self.zone_input(&ctx)),
        );
        let prep_ms = started.elapsed().as_secs_f64() * 1000.0;
        crate::perf_probe::lap("hl_keys");
        let reusable = self
            .cache
            .as_ref()
            .is_some_and(|c| c.key == key && c.viewport == viewport);
        if !reusable {
            let kept = self.cache.is_some();
            // What dropped the picture (perf15): the call that cleared it, or the full key.
            let why = self.hud_profile.then(|| {
                if kept {
                    "full key or viewport changed".to_string()
                } else {
                    self.cache_dropped_at.take().map_or_else(
                        || "no picture yet".to_string(),
                        |l| {
                            let file = l.file().rsplit(['/', '\\']).next().unwrap_or("?");
                            format!("dropped at {file}:{}", l.line())
                        },
                    )
                }
            });
            self.cache = None;
            let layer = self.repaint_all(viewport, key, zones, &ctx, world, hero);
            if self.hud_profile {
                let ms = started.elapsed().as_secs_f64() * 1000.0;
                crate::perf_probe::hud_full(why.as_deref().unwrap_or("?"), ms);
                eprintln!(
                    "profile: HUD full repaint {ms:.2} ms (prep {prep_ms:.1}: menu prewarm {prewarm_ms:.1}, pics {pump_ms:.1}) ({} texels, cache kept {kept}, {})",
                    u64::from(viewport.0) * u64::from(viewport.1),
                    why.as_deref().unwrap_or("?")
                );
            }
            return layer;
        }
        let mut cache = self.cache.take()?;
        if self.cutscene.is_some() {
            // The zone keys are kept with the picture as the usual paths do (the whole picture
            // is repainted when the cutscene ends, so they only have to stay honest meanwhile).
            cache.zones = zones;
            return self.cutscene_layer(viewport, cache, &ctx, world, hero, day_mask, started);
        }
        // The game menu closed: the picture from before it opened comes back (the menu's dim
        // covers the whole canvas and cannot be taken off), and the usual comparison below
        // repaints whatever changed since (menuperf-r59). No snapshot: paint it all.
        let mut menu_toggled = false;
        if zones.menu.is_none() && cache.zones.menu.is_some() {
            match self.menu_under.take() {
                Some(under) if under.key == key && under.viewport == viewport => {
                    self.hud_rev += 1;
                    cache = *under;
                    cache.rev = self.hud_rev;
                    cache.base_rev = self.hud_rev;
                    // The bust's difference box belongs to the picture the selection showed
                    // before the menu: the first picture after the close repaints the zone
                    // whole (A9).
                    self.bust_whole = true;
                    menu_toggled = true;
                }
                _ => {
                    let layer = self.repaint_all(viewport, key, zones, &ctx, world, hero);
                    crate::perf_probe::hud_full(
                        "menu closed without its snapshot",
                        started.elapsed().as_secs_f64() * 1000.0,
                    );
                    return layer;
                }
            }
        }
        let mut dim = false;
        let scale = UiScale::filling(viewport.0, viewport.1);
        let zone = sf_ui::hud::HudZones::new(scale);
        let mut damage: Vec<Rect> = Vec::new();
        // The cursor's and the tooltip's boxes: a zone they cover is painted over, see below.
        let mut pointer_damage: Vec<Rect> = Vec::new();
        let mut profile_zones: Vec<&'static str> = Vec::new();
        let before = &cache.zones;
        if zones.day != before.day {
            profile_zones.push("clock");
            damage.push(zone.clock);
        }
        if zones.life != before.life
            || zones.mana != before.mana
            || zones.avatar_life != before.avatar_life
            || zones.avatar_mana != before.avatar_mana
        {
            profile_zones.push("bars");
            damage.extend(zone.bars);
        }
        if zones.xp != before.xp {
            profile_zones.push("xp");
            // The bar's whole drawn extent, not the fill's slot: the frame's art reaches past it
            // and the bar goes when a figure without experience is selected (see
            // [`sf_ui::hud::Hud::xp_extent`]).
            damage.push(surface_rect(self.hud.xp_extent(), 2, scale));
        }
        // Any change to the map (mark, dots, fog, veil, alerts) repaints the minimap's zone. The
        // zone is painted from its kept base when nothing else is over it (`hud_minimap`), else
        // replayed; which one is settled once the other damage is known, below.
        let map_changed = zones.map != before.map;
        if map_changed {
            profile_zones.push("minimap");
        }
        if zones.notice != before.notice {
            profile_zones.push("notice");
            damage.push(zone.notice);
        }
        if zones.info != before.info {
            profile_zones.push("info text");
            damage.push(zone.info);
        }
        for (rect, (now, was)) in zone
            .resource
            .iter()
            .zip(zones.resources.iter().zip(before.resources.iter()))
        {
            if now != was {
                profile_zones.push("resource amount");
                damage.push(*rect);
            }
        }
        // The race quick-access buttons: which races have workers, and the two counts each shows.
        // A slot that appears or goes away repaints the row of faces (and the global build menu
        // button, which shows, hides and moves with them: under the occupied slot, UI-01-52,
        // O5-43). A count that moved - a worker hired, assigned or selected - repaints only the
        // label it is drawn in (perf23: the whole row was re-cut and re-sampled for two digits,
        // 10-13 ms of a placement's HUD repaint at 1080p).
        let mut row_moved = false;
        // Per slot: the available count moved, the selected count moved.
        let mut counts_moved = [(false, false); sf_ui::hud::WORKER_SLOTS];
        for i in 0..sf_ui::hud::WORKER_SLOTS {
            let (now, was) = (
                zones.worker_slots.get(i).copied().flatten(),
                before.worker_slots.get(i).copied().flatten(),
            );
            if now.map(|s| s.race) != was.map(|s| s.race) {
                row_moved = true;
            } else if let (Some(now), Some(was)) = (now, was) {
                if let Some(slot) = counts_moved.get_mut(i) {
                    *slot = (now.available != was.available, now.selected != was.selected);
                }
            }
        }
        if row_moved {
            profile_zones.push("worker slots");
            damage.extend(
                (0..sf_ui::hud::WORKER_SLOTS)
                    .map(|i| surface_rect(sf_ui::hud::group_slot(i), 2, scale)),
            );
            damage.push(zone.build_row);
        } else if counts_moved.iter().any(|(a, s)| *a || *s) {
            profile_zones.push("worker counts");
            for (i, (available_moved, selected_moved)) in counts_moved.iter().enumerate() {
                // The count's own box (the ink of a few digits and its shadow): the button's face
                // and frame stay as they are.
                for (moved, available) in [(*selected_moved, false), (*available_moved, true)] {
                    if !moved {
                        continue;
                    }
                    damage.push(surface_rect(
                        sf_ui::hud::worker_count_box(i, available),
                        0,
                        scale,
                    ));
                }
            }
        }
        if zones.strip != before.strip {
            // The command strip's five mode icons (H10/H11) above the detail window.
            profile_zones.push("command strip");
            damage.push(zone.strip);
        }
        if zones.press != before.press {
            // The pressed face shows while a button is held and ends with its release: the panel
            // it is drawn on and the portraits it can be.
            profile_zones.push("press");
            damage.push(zone.panel);
            damage.push(zone.detail);
        }
        if zones.dialog_on != before.dialog_on {
            // A dialog takes the bottom panel, the quick spell bar and the strip away (or gives
            // them back) and puts the npc's square in the minimap's place (O5-43).
            profile_zones.push("dialog panel");
            damage.push(zone.panel);
            damage.push(zone.strip);
            damage.push(zone.minimap);
            // The quick bar's listed spells only: its empty rows draw nothing, and its columns
            // would join the panel's box into most of the picture.
            damage.extend(
                self.hud
                    .quick_drawn_cells()
                    .into_iter()
                    .map(|a| surface_rect(a, 2, scale)),
            );
        } else if zones.dialog != before.dialog {
            // A turn of the running dialog: its line, its answers, its speaker.
            profile_zones.push("dialog turn");
            damage.push(zone.dialog_text);
        }
        // The titled detail view's band as the panel lays it out now (A1).
        let band_now = self
            .rts_view
            .detail_band(sf_ui::rtspanel::RtsView::detail_line(&self.fonts));
        if zones.rts_title != before.rts_title
            || zones.rts_lines != before.rts_lines
            || zones.rts_bar != before.rts_bar
        {
            // The building's title, state lines and construction bar: the band's pieces as the
            // panel draws them ([`sf_ui::rtspanel::DetailBand`]), old and new, so a row that
            // moved repaints where it was as well as where it is. A1: the zones sat at the top
            // of the detail window while the band is drawn at its bottom, and the percent and
            // the bar froze at the values they had when the building was selected.
            profile_zones.push("RTS detail band");
            match (cache.detail_band, band_now) {
                (Some(was), Some(now)) if was == now => {
                    if zones.rts_title != before.rts_title {
                        damage.push(surface_rect(now.title, 2, scale));
                    }
                    if zones.rts_lines != before.rts_lines {
                        damage.push(surface_rect(now.lines, 2, scale));
                    }
                    if let (true, Some(bar)) = (zones.rts_bar != before.rts_bar, now.bar) {
                        damage.push(surface_rect(bar, 2, scale));
                    }
                }
                (was, now) => {
                    // The rows moved (a line more or fewer, the worker slots, the bar
                    // appearing): the band where it was and where it is.
                    for band in [was, now].into_iter().flatten() {
                        damage.push(surface_rect(band.band, 2, scale));
                        damage.extend(band.bar.map(|bar| surface_rect(bar, 2, scale)));
                    }
                }
            }
        }
        if zones.rts_monument != before.rts_monument {
            profile_zones.push("RTS monument (detail)");
            damage.push(zone.detail);
        }
        if zones.rts_detail != before.rts_detail {
            profile_zones.push("RTS building (picture, worker slots)");
            damage.push(zone.detail);
        }
        if zones.rts_queue_bar != before.rts_queue_bar {
            profile_zones.push("RTS monument bar");
            damage.push(zone.rts_queue_bar);
        }
        for (rect, (now, was)) in zone
            .command
            .iter()
            .zip(zones.rts_buttons.iter().zip(before.rts_buttons.iter()))
        {
            if now != was {
                profile_zones.push("RTS command slot");
                damage.push(*rect);
            }
        }
        if zones.spell_art != before.spell_art {
            profile_zones.push("command row (icons)");
            damage.push(zone.selection);
            // The quick bar's icons are loaded and cleared with the row's (O5-11).
            damage.extend(zone.quick_bar);
        }
        for (rect, (now, was)) in zone
            .command
            .iter()
            .zip(zones.spells.iter().zip(before.spells.iter()))
        {
            if now != was {
                // One slot's picture changed: the grey sweep, its count or its disabled frame.
                profile_zones.push("command slot");
                damage.push(*rect);
            }
        }
        let sel_now = self.sel_key(ctx.state);
        if cache.sel != sel_now || !cache.pending.is_empty() {
            // The pictures a fresh paint would make first (the detail bust, the control group
            // and hero button faces): the partial paint draws from the same ones.
            self.ensure_busts(scale);
            self.ensure_control_group_pics(scale);
            self.ensure_hero_button_pics(scale);
        }
        if !cache.pending.is_empty() {
            profile_zones.push("buttons");
            damage.append(&mut cache.pending);
        }
        if cache.sel != sel_now {
            // A new selection (PERF-01-70): the detail view, its life and mana lines and the
            // command panel (the RTS panel's text and buttons, the spell slots) show it. The
            // zones that carry their own keys (the minimap's dots, the resources, the clock)
            // repaint by those.
            profile_zones.push("selection");
            damage.push(zone.detail);
            damage.push(zone.bars[1]);
            damage.extend(zone.command);
            // The control groups' define tabs show whether anything is selected (0x009E5AA0,
            // UI-01-75: all disabled with nothing selected); they were left out and kept the old
            // look after a selection was made or emptied (6995 pixels at 1080p).
            damage.extend(
                (0..sf_ui::hud::CONTROL_GROUPS)
                    .map(|i| surface_rect(sf_ui::hud::control_group_define(i), 2, scale)),
            );
        }
        if zones.pics != before.pics {
            // A finished bust picture (an animation step or a new selection): the detail view.
            // Only the box the new picture differs in repaints, when the last pictures told
            // (a first picture or a multi-selection cell leaves none: the whole zone).
            profile_zones.push("detail (bust)");
            if self.hud.dialog_mode() {
                // The dialog's two squares: the NPC's in the detail view's place, the hero's in
                // the minimap holder's (UI-01-195). They are not the detail view's picture, so
                // the last detail bust's difference box does not apply: both zones repaint.
                damage.push(zone.detail);
                damage.push(zone.minimap);
                self.bust_diff = None;
                self.bust_whole = false;
            } else {
                damage.push(self.bust_zone_damage(scale, zone.detail));
                // This frame paints what the boxes held; the next pictures start new ones.
                self.bust_diff = None;
                self.bust_whole = false;
            }
            // The avatar button's head is still (UI-01-89c): its zone repaints only when its own
            // picture changed, not with every detail bust step (perf-r68).
            if zones.avatar_pic != before.avatar_pic {
                damage.push(zone.avatar);
            }
        }
        if zones.multi != before.multi {
            profile_zones.push("detail (multi)");
            damage.push(zone.detail);
        }
        if zones.status != before.status {
            // A status icon's time-left bar or seconds changed (UI-01-81b).
            profile_zones.push("detail (status clocks)");
            damage.push(zone.detail);
        }
        if zones.menu != before.menu {
            // The dialog's tooltip box is measured with the window's faces.
            self.ensure_hud_fonts(viewport.1);
            let page = self.menu_window().map_or(0, |w| w.page());
            match (zones.menu, before.menu) {
                (Some(_), Some(_)) => {
                    // Only the hovered or pressed control changed: its old and its new area.
                    // Anything else about the dialog: the rectangle of the page it had and
                    // the page it has, and the box of the tooltip it showed and shows.
                    let now = self.menu_painted_now(viewport);
                    match (&self.menu_painted, &now) {
                        (Some(was), Some(now))
                            if was.shape == now.shape && was.hot.is_some() && now.hot.is_some() =>
                        {
                            profile_zones.push("menu control");
                            for area in was.hot.iter().flatten().chain(now.hot.iter().flatten()) {
                                damage.push(surface_rect(*area, HOT_MARGIN, scale));
                            }
                            // The tooltip of the old and the new hover: its box only.
                            damage.extend(was.tip);
                            damage.extend(now.tip);
                        }
                        (was, now) => {
                            profile_zones.push("menu");
                            damage.push(zone.menu(page));
                            if let Some(was) = was {
                                damage.push(zone.menu(was.page));
                                damage.extend(was.tip);
                            }
                            if let Some(now) = now {
                                damage.extend(now.tip);
                            }
                            // The confirm box's veil covers the whole window, up or taken away.
                            if was.as_ref().is_some_and(|w| w.confirm)
                                || now.as_ref().is_some_and(|n| n.confirm)
                            {
                                damage.push(Rect::new(0, 0, viewport.0, viewport.1));
                            }
                        }
                    }
                }
                (Some(_), None) => {
                    // The menu opened: its dim covers the whole canvas, laid over the kept
                    // picture; the dialog's rectangle (and its tooltip) is painted as usual.
                    // The picture before it is kept for the close, with the boxes this frame
                    // still owes: its pixels are from before them, and the drain above emptied
                    // `pending` (A9: a control group's or a hero button's change that landed on
                    // this frame was lost for good).
                    self.menu_under = Some(Box::new(cache.snapshot(damage.clone())));
                    profile_zones.push("menu opened");
                    dim = true;
                    menu_toggled = true;
                    damage.push(zone.menu(page));
                    damage.extend(self.menu_painted_now(viewport).and_then(|m| m.tip));
                }
                // Closed: the picture came back above.
                (None, _) => {}
            }
        } else if zones.menu.is_some() {
            // The dialog's tooltip follows the pointer, which its key does not carry: a move over
            // the same control repaints the tooltip's old and new box (O5-12, as `menu_layer`).
            self.ensure_hud_fonts(viewport.1);
            let was = self.menu_painted.as_ref().and_then(|m| m.tip);
            let now = self.menu_painted_now(viewport).and_then(|m| m.tip);
            if was != now {
                profile_zones.push("menu tooltip");
                damage.extend(was);
                damage.extend(now);
            }
        }
        let interaction = self.hud.interaction();
        let hot = self.hud.hot_areas();
        let tip_now = self.current_tip(&ctx);
        let pointer_moved =
            menu_toggled || self.pointer != cache.pointer || tip_now != cache.tip_content;
        let interaction_changed = interaction != cache.interaction;
        // The cursor follows the pointer: its old box and the new one are repainted. The window
        // pointer can move within one canvas pixel, so the drawn rectangle - not the canvas
        // position - decides (the round-36 lag finding).
        let cursor_now = self.cursor_rect(scale);
        let cursor_moved =
            self.cursor_kind != cache.cursor_kind || cursor_now != cache.cursor || pointer_moved;
        if interaction_changed {
            for area in cache.hot.iter().flatten().chain(hot.iter().flatten()) {
                damage.push(surface_rect(*area, HOT_MARGIN, scale));
            }
        }
        // The quest book shows the text of the step under the pointer; nothing else of the window
        // follows the pointer (an item in hand is part of the full key, the tooltip has its own
        // box). The boxes to repaint are the ones the windows were painted in - `cache.window`
        // was only ever written by a whole repaint, so after a partial open (UI-TREE-17) it was
        // `None` and the hovered step's text neither appeared nor cleared (A4).
        let window_hover = self.window_hover();
        if window_hover != cache.window_hover {
            profile_zones.push("window (hover)");
            damage.extend(cache.windows_at.iter().copied());
        }
        // The windows changed (UI-TREE-17): where they were painted and where they are now.
        let windows_now = self.windows_extent(scale);
        let mut window_damage: Vec<Rect> = Vec::new();
        if wkey != cache.windows {
            profile_zones.push("windows");
            window_damage.extend(cache.windows_at.iter().copied());
            window_damage.extend(windows_now.iter().copied());
        }
        // The pointer over the build menu: the boxes it changes (the menu's own change above
        // covers them all).
        let build_pointer = self.build_pointer();
        if wkey == cache.windows && build_pointer != cache.build_pointer {
            profile_zones.push("build menu pointer");
            damage.extend(self.build_pointer_damage(cache.build_pointer, build_pointer, scale));
        }
        // The cursor follows the pointer: its old box and the new one are repainted.
        if cursor_moved {
            pointer_damage.extend(cache.cursor);
            pointer_damage.extend(cursor_now);
        }
        self.ensure_hud_fonts(viewport.1);
        crate::perf_probe::lap("hl_prepaint");
        let mut tip = cache.tip;
        // The picture is taken out of its `Arc` only when the tooltip's box is measured (perf15):
        // taking it copies the whole picture whenever the window still holds the last one, which
        // it does on every frame; a frame where nothing changed (almost every frame of a quiet
        // scene) made that copy - 8 MB at 1080p, 33 MB at 4K - for nothing.
        // The tooltip's box is measured on the frame's work surface (a clip of no pixels: nothing
        // is written), which the damage below then paints on - one take, not two.
        let mut measured: Option<Surface> = None;
        let mut measured_spare = false;
        if pointer_moved || interaction_changed {
            // The tooltip follows the pointer: the old box and the new one are repainted.
            pointer_damage.extend(cache.tip);
            let work = work_surface(&mut cache)?;
            measured_spare = work.is_spare();
            let mut surface = work.into_surface();
            let fonts = self.hud_fonts.as_ref().map_or(&self.fonts, |(_, f)| f);
            surface.set_clip(Some(Rect::new(0, 0, 0, 0)));
            tip = self.draw_tooltip(&mut surface, fonts, scale, &ctx);
            surface.set_clip(None);
            pointer_damage.extend(tip);
            measured = Some(surface);
        }
        let map_rect = zone.minimap;
        let fast_map = map_changed
            && !self.minimap_overlaid()
            && !damage.iter().any(|d| hud_minimap::overlaps(*d, map_rect))
            && !window_damage
                .iter()
                .any(|d| hud_minimap::overlaps(*d, map_rect));
        // The zone's repaint box (perf-r48): the whole zone, unless the camera's view mark is the
        // only thing that moved and no pointer box waits on the zone - then only the mark's old
        // and new boxes are repainted, and the picture is the same pixel for pixel.
        let pointer_quiet = pointer_damage.is_empty();
        let prev_map = cache.zones.map;
        let only_mark_moved = prev_map.fog == zones.map.fog
            && prev_map.day == zones.map.day
            && prev_map.hero_cell == zones.map.hero_cell
            && prev_map.dots == zones.map.dots
            && prev_map.alerts == zones.map.alerts
            && prev_map.camera.is_some()
            && zones.map.camera.is_some();
        let mark_now = if fast_map {
            self.minimap_mark_box(scale, ctx.state)
        } else {
            None
        };
        let map_clip = hud_minimap::mark_clip(
            map_rect,
            fast_map,
            pointer_quiet,
            only_mark_moved,
            cache.minimap_mark,
            mark_now,
        );
        if map_changed && !fast_map {
            damage.push(map_rect);
        }
        for p in pointer_damage {
            if fast_map {
                // The part of a pointer box outside the zone; the zone itself is painted whole.
                damage.extend(hud_minimap::minus(p, map_rect));
            } else {
                damage.push(p);
            }
        }
        let damage = merge_rects(damage);
        // The windows' rectangles are not counted against the "repaint it all in one go" rule below:
        // the inventory's frame is over half the canvas, and its repaint is still far less than the
        // whole picture (the HUD's own parts under it are few).
        let area: u64 = damage.iter().map(|r| u64::from(r.w) * u64::from(r.h)).sum();
        let damage = if window_damage.is_empty() {
            damage
        } else {
            let mut all = damage;
            all.extend(window_damage);
            merge_rects(all)
        };
        crate::perf_probe::lap("hl_damage");
        let whole = u64::from(viewport.0) * u64::from(viewport.1);
        crate::perf_probe::lap("hl_unchanged_check");
        if damage.is_empty() && !fast_map {
            super::hud_cache::count_repaint(|s| s.unchanged += 1);
            if let Some(surface) = measured {
                Self::restore_work(&mut cache, surface, measured_spare);
            }
            if self.hud_profile {
                eprintln!(
                    "profile: HUD repaint {:.2} ms, nothing changed",
                    started.elapsed().as_secs_f64() * 1000.0
                );
            }
            cache.zones = zones;
            cache.sel = sel_now;
            cache.pointer = self.pointer;
            cache.interaction = interaction;
            cache.hot = hot;
            cache.window_hover = window_hover;
            cache.windows = wkey;
            cache.windows_at = windows_now;
            cache.build_pointer = build_pointer;
            cache.detail_band = band_now;
            cache.tip = tip;
            cache.tip_content = tip_now;
            cache.cursor = cursor_now;
            cache.cursor_kind = self.cursor_kind;
            let layer = cache.layer();
            self.cache = Some(cache);
            self.note_menu_painted(viewport);
            if self.hud_verify && day_mask == DAY_STEP_MASK {
                self.verify_hud(viewport, &ctx, world, hero, &[], &[]);
            }
            return Some(layer);
        }
        if area * 2 > whole {
            // Most of the picture would be repainted: do it in one go.
            self.clear_cache();
            let layer = self.repaint_all(viewport, key, zones, &ctx, world, hero);
            if self.hud_profile {
                let ms = started.elapsed().as_secs_f64() * 1000.0;
                crate::perf_probe::hud_full(
                    &format!("wide damage: {}", profile_zones.join("+")),
                    ms,
                );
                eprintln!("profile: HUD full repaint {ms:.2} ms ({area} of {whole} texels wanted)");
            }
            return layer;
        }
        // The finished bust pictures were taken once, at the top of the frame (`pump_pics`), with
        // the zone keys: taking more here would paint pictures the zones never saw (menufix-r59).
        self.ensure_busts(scale);
        self.ensure_npc_pic(scale);
        self.ensure_control_group_pics(scale);
        self.ensure_hero_button_pics(scale);
        self.ensure_inventory_hero(scale);
        self.ensure_backdrop(viewport, scale);
        crate::perf_probe::lap("hl_ensure");
        let mut surface = match measured.take() {
            Some(surface) => surface,
            None => work_surface(&mut cache)?.into_surface(),
        };
        crate::perf_probe::lap("hl_take");
        let fonts = self.hud_fonts.as_ref().map_or(&self.fonts, |(_, f)| f);
        if dim {
            // The menu's veil over the kept picture (the dialog's own rectangle is cleared and
            // painted again below, veil included).
            surface.set_clip(None);
            let mut paint = sf_ui::Paint::filling(&mut surface, &self.fonts, fonts);
            paint.fill((0, 0, 1024, 768), [0, 0, 0, 192]);
        }
        let scene = self.hud_scene(world, hero);
        let mut painted = PaintOut::default();
        let mut paint_ms = 0.0;
        // Each box and what it took, for the line a slow repaint prints (profile runs only).
        let mut rect_ms: Vec<(Rect, f64)> = Vec::new();
        for rect in &damage {
            if hud_minimap::overlaps(*rect, map_rect) {
                // A replay over the zone changes what the base was taken from: it is taken again.
                // The view mark's box is dropped with it: it is stale after any repaint outside
                // the narrow one, and a later narrow repaint must not trust it (a mark left where
                // the replay drew it would survive the union's clip, perf-r48).
                cache.minimap_base = None;
                cache.minimap_mark = None;
            }
            surface.set_clip(Some(*rect));
            surface.clear_rect(*rect);
            let began = std::time::Instant::now();
            painted = self.paint(&mut surface, fonts, scale, &scene, &ctx, PaintMode::PARTIAL);
            let ms = began.elapsed().as_secs_f64() * 1000.0;
            paint_ms += ms;
            if self.hud_profile {
                rect_ms.push((*rect, ms));
            }
        }
        let damage_ms = paint_ms;
        crate::perf_probe::lap("hl_rects");
        if fast_map {
            let began = std::time::Instant::now();
            let key = self.minimap_key(viewport, ctx.state);
            let base = match cache.minimap_base.take() {
                Some(base) if base.key == key => Some(base),
                _ => {
                    super::hud_cache::count_repaint(|s| s.minimap_bases += 1);
                    self.minimap_base(key, map_rect, fonts, scale, &scene, &ctx)
                }
            };
            match base {
                Some(base) => {
                    painted.tip = self.paint_minimap_zone(
                        &mut surface,
                        &base,
                        map_clip,
                        fonts,
                        scale,
                        &scene,
                        &ctx,
                    );
                    cache.minimap_base = Some(base);
                    cache.minimap_mark = mark_now;
                }
                None => {
                    // No base (the surface could not be made): the zone is replayed.
                    surface.set_clip(Some(map_rect));
                    surface.clear_rect(map_rect);
                    painted =
                        self.paint(&mut surface, fonts, scale, &scene, &ctx, PaintMode::PARTIAL);
                    cache.minimap_mark = mark_now;
                }
            }
            paint_ms += began.elapsed().as_secs_f64() * 1000.0;
        }
        crate::perf_probe::lap("hl_zone");
        super::hud_cache::count_repaint(|s| {
            s.partial += 1;
            s.minimap_zone += u64::from(fast_map);
            for z in &profile_zones {
                *s.zones.entry(*z).or_insert(0) += 1;
            }
        });
        surface.set_clip(None);
        if self.hud_profile {
            let zones = if profile_zones.is_empty() {
                "none".to_string()
            } else {
                profile_zones.join(", ")
            };
            let ms = started.elapsed().as_secs_f64() * 1000.0;
            crate::perf_probe::hud_partial(&zones, ms);
            eprintln!(
                "profile: HUD repaint {ms:.2} ms (prep {prep_ms:.2}, paint {paint_ms:.2}, rects {damage_ms:.2}), {} rect(s), {area} of {whole} texels; zones: {zones}",
                damage.len()
            );
            if damage_ms >= SLOW_REPAINT_MS {
                let boxes: Vec<String> = rect_ms
                    .iter()
                    .map(|(r, ms)| format!("{}x{} at {},{} {ms:.1} ms", r.w, r.h, r.x, r.y))
                    .collect();
                eprintln!(
                    "profile: slow HUD repaint {damage_ms:.1} ms, zones: {zones}; build menu {}; boxes: {}",
                    if self.build_menu.is_some() { "open" } else { "closed" },
                    boxes.join("; ")
                );
            }
        }
        // The painted picture is the kept one; the one from before stays as the spare the next
        // paint brings up to date by copying this frame's rectangles (PERF-01-72, O5-43).
        let old_rev = cache.rev;
        let old = std::mem::replace(&mut cache.frame, Arc::new(surface.into_frame()));
        if old.width > 0 {
            cache.spare = old;
            cache.spare_rev = old_rev;
        }
        self.hud_rev += 1;
        cache.rev = self.hud_rev;
        cache.changes.extend(
            damage
                .iter()
                .chain(fast_map.then_some(&map_rect))
                .map(|r| (self.hud_rev, *r)),
        );
        if dim {
            cache
                .changes
                .push((self.hud_rev, Rect::new(0, 0, viewport.0, viewport.1)));
        }
        cache.trim_changes();
        cache.zones = zones;
        cache.sel = sel_now;
        cache.pointer = self.pointer;
        cache.interaction = interaction;
        cache.hot = hot;
        cache.window_hover = window_hover;
        cache.windows = wkey;
        cache.windows_at = windows_now;
        cache.build_pointer = build_pointer;
        cache.detail_band = band_now;
        cache.tip = painted.tip;
        cache.tip_content = tip_now;
        cache.cursor = cursor_now;
        cache.cursor_kind = self.cursor_kind;
        let layer = cache.layer();
        self.cache = Some(cache);
        self.note_menu_painted(viewport);
        if self.hud_verify && day_mask == DAY_STEP_MASK {
            self.verify_hud(viewport, &ctx, world, hero, &damage, &profile_zones);
        }
        Some(layer)
    }

    /// A measured picture (the tooltip's box pass painted nothing) goes back where it came from:
    /// the kept picture, or the spare with the current revision.
    fn restore_work(cache: &mut HudCache, surface: Surface, spare: bool) {
        if spare {
            cache.spare_rev = cache.rev;
            cache.spare = Arc::new(surface.into_frame());
        } else {
            cache.frame = Arc::new(surface.into_frame());
        }
    }

    /// The HUD's picture while a cutscene runs: the letterbox and the subtitle, no HUD part at
    /// all (CUTSCENE-01-03, [`GameUi::paint`]). The clock, the minimap and the pointer zones
    /// change under it and must not repaint - they would draw the HUD over the cinematic - so
    /// the screen's own key decides: a subtitle line or a step of the bars' slide repaints the
    /// boxes they cover, old and new, and anything else hands the window the picture it has.
    // A frame's context (the viewport, the picture's cache, what it is painted from and the
    // self-check's reference) does not split usefully: the caller has all of it in hand.
    #[allow(clippy::too_many_arguments)]
    fn cutscene_layer(
        &mut self,
        viewport: (u32, u32),
        mut cache: HudCache,
        ctx: &PaintCtx<'_>,
        world: &World,
        hero: u16,
        day_mask: u16,
        started: std::time::Instant,
    ) -> Option<HudLayer> {
        let Some((cut_key, pic_key, boxes)) = self.cutscene_paint(viewport, world.tick) else {
            let layer = cache.layer();
            self.cache = Some(cache);
            return Some(layer);
        };
        // What a change covers: a bar whose height moved (its old and new box), the subtitle's
        // box (a new line, or the label moving with the bars) and the portrait's box (a new
        // speaker, a new line, a resize, an animation step, or moving with the bars).
        let mut damage: Vec<Rect> = Vec::new();
        let same_screen = cache
            .cutscene
            .as_ref()
            .is_some_and(|(k, _, _)| *k == cut_key);
        let same_pic = cache
            .cutscene
            .as_ref()
            .is_some_and(|(_, k, _)| *k == pic_key);
        if !same_screen || !same_pic {
            if let Some((_, _, was)) = cache.cutscene.as_ref() {
                for i in 0..2usize {
                    if boxes.get(i) != was.get(i) {
                        damage.extend(boxes.get(i).copied());
                        damage.extend(was.get(i).copied());
                    }
                }
                if !same_screen {
                    damage.extend(was.get(2).copied());
                    damage.extend(boxes.get(2).copied());
                }
                damage.extend(was.get(3).copied());
                damage.extend(boxes.get(3).copied());
            } else {
                damage.extend(boxes.iter().copied());
            }
        }
        let damage = merge_rects(damage);
        if damage.is_empty() {
            // Nothing on the screen changed: the picture the window holds comes back.
            cache.cutscene = Some((cut_key, pic_key, boxes));
            let layer = cache.layer();
            self.cache = Some(cache);
            if self.hud_verify && day_mask == DAY_STEP_MASK {
                self.verify_hud(viewport, ctx, world, hero, &[], &[]);
            }
            return Some(layer);
        }
        let scale = UiScale::filling(viewport.0, viewport.1);
        self.ensure_hud_fonts(viewport.1);
        let fonts = self.hud_fonts.as_ref().map_or(&self.fonts, |(_, f)| f);
        let scene = self.hud_scene(world, hero);
        let mut surface = work_surface(&mut cache)?.into_surface();
        let mut paint_ms = 0.0;
        for rect in &damage {
            surface.set_clip(Some(*rect));
            surface.clear_rect(*rect);
            let began = std::time::Instant::now();
            self.paint(&mut surface, fonts, scale, &scene, ctx, PaintMode::PARTIAL);
            paint_ms += began.elapsed().as_secs_f64() * 1000.0;
        }
        surface.set_clip(None);
        if self.hud_profile {
            let area: u64 = damage.iter().map(|r| u64::from(r.w) * u64::from(r.h)).sum();
            let whole = u64::from(viewport.0) * u64::from(viewport.1);
            let ms = started.elapsed().as_secs_f64() * 1000.0;
            crate::perf_probe::hud_partial("cutscene (letterbox + subtitle)", ms);
            eprintln!(
                "profile: HUD repaint {ms:.2} ms (paint {paint_ms:.2}), {} rect(s), {area} of {whole} texels; zones: cutscene",
                damage.len()
            );
        }
        let old_rev = cache.rev;
        let old = std::mem::replace(&mut cache.frame, Arc::new(surface.into_frame()));
        if old.width > 0 {
            cache.spare = old;
            cache.spare_rev = old_rev;
        }
        self.hud_rev += 1;
        cache.rev = self.hud_rev;
        cache
            .changes
            .extend(damage.iter().map(|r| (self.hud_rev, *r)));
        cache.trim_changes();
        cache.cutscene = Some((cut_key, pic_key, boxes));
        let layer = cache.layer();
        self.cache = Some(cache);
        if self.hud_verify && day_mask == DAY_STEP_MASK {
            self.verify_hud(viewport, ctx, world, hero, &damage, &[]);
        }
        Some(layer)
    }

    /// What the cutscene screen shows now: a hash of its key (the bars' height and its line),
    /// the portrait picture's revision and the boxes it paints (surface pixels). `None` while
    /// no cutscene runs.
    fn cutscene_paint(&mut self, viewport: (u32, u32), tick: u64) -> Option<(u64, u64, Vec<Rect>)> {
        self.cutscene.as_ref()?;
        self.ensure_hud_fonts(viewport.1);
        let scale = UiScale::filling(viewport.0, viewport.1);
        let fonts = self.hud_fonts.as_ref().map_or(&self.fonts, |(_, f)| f);
        let screen = self.cutscene.as_ref()?;
        Some((
            hash_of(&screen.key(tick)),
            self.cutscene_pic_rev,
            screen.boxes(fonts, scale, viewport, tick),
        ))
    }

    /// Paint the whole HUD picture anew (the cache is empty or something big changed).
    pub(super) fn repaint_all(
        &mut self,
        viewport: (u32, u32),
        key: u64,
        zones: ZoneKeys,
        ctx: &PaintCtx<'_>,
        world: &World,
        hero: u16,
    ) -> Option<HudLayer> {
        super::hud_cache::count_repaint(|s| s.full += 1);
        let (frame, painted) = self.fresh_frame(viewport, ctx, world, hero, true)?;
        // The whole picture holds the current detail pictures: no box is owed.
        self.bust_diff = None;
        self.bust_whole = false;
        self.hud_rev += 1;
        let scale = UiScale::filling(viewport.0, viewport.1);
        // A whole repaint of a cutscene's picture holds the letterbox as it is drawn now: the
        // next line or slide step repaints the boxes it covers ([`GameUi::cutscene_layer`]).
        let cutscene = self.cutscene_paint(viewport, world.tick);
        let cache = HudCache {
            viewport,
            key,
            windows: self.windows_key(ctx),
            windows_at: self.windows_extent(scale),
            build_pointer: self.build_pointer(),
            zones,
            pointer: self.pointer,
            window_hover: self.window_hover(),
            interaction: self.hud.interaction(),
            hot: self.hud.hot_areas(),
            tip: painted.tip,
            tip_content: self.current_tip(ctx),
            cursor: self.cursor_rect(scale),
            cursor_kind: self.cursor_kind,
            detail_band: self
                .rts_view
                .detail_band(sf_ui::rtspanel::RtsView::detail_line(&self.fonts)),
            cutscene,
            // The spare is the same picture: the next paint paints into it (it is ours alone)
            // and copies only the rectangles it changes, never the whole picture (PERF-01-72,
            // O5-43). One copy per whole repaint, which costs tens of milliseconds already.
            spare: Arc::new(frame.clone()),
            spare_rev: self.hud_rev,
            frame: Arc::new(frame),
            rev: self.hud_rev,
            base_rev: self.hud_rev,
            changes: Vec::new(),
            minimap_base: None,
            minimap_mark: None,
            sel: self.sel_key(ctx.state),
            pending: Vec::new(),
        };
        let layer = cache.layer();
        self.cache = Some(cache);
        self.note_menu_painted(viewport);
        Some(layer)
    }

    /// Settle the HUD's worker-built pictures for a capture (r47): the live `hud_layer` path does
    /// not wait for the bust worker, so a scenario capture could catch the previous step's
    /// picture and differ between two runs of the same script.
    pub fn settle_busts(&mut self, viewport: (u32, u32)) {
        self.settle_pics(UiScale::filling(viewport.0.max(1), viewport.1.max(1)));
    }

    /// Force the next HUD paint to repaint the whole picture (r47: a scenario capture must not
    /// depend on which frames the run before it repainted).
    #[track_caller]
    pub fn invalidate_hud(&mut self) {
        self.clear_cache();
    }

    /// Drop the kept HUD picture: the next paint is a whole repaint. The caller's place is kept
    /// for the profile (`OPENFORCE_PROFILE` counts each whole repaint against what dropped it).
    /// The picture kept from before the game menu goes with it: whatever invalidated this picture
    /// (a new text language, the font source, the rune catalog's tips) invalidates that one too,
    /// and restoring it after the menu closed showed the old language and its glyph sheets (A8).
    #[track_caller]
    pub(super) fn clear_cache(&mut self) {
        if self.cache.is_some() {
            self.cache_dropped_at = Some(std::panic::Location::caller());
        }
        self.cache = None;
        self.menu_under = None;
    }

    /// The whole HUD picture painted anew, and what the painting measured.
    pub(super) fn fresh_frame(
        &mut self,
        viewport: (u32, u32),
        ctx: &PaintCtx<'_>,
        world: &World,
        hero: u16,
        use_backdrop: bool,
    ) -> Option<(Frame, PaintOut)> {
        let (w, h) = viewport;
        let scale = UiScale::filling(w, h);
        crate::perf_probe::lap("hf_pre");
        self.ensure_hud_fonts(h);
        crate::perf_probe::lap("hf_fonts");
        // The HUD's worker-built pictures (the busts, the avatar's and the buttons' faces) are
        // its own; a cutscene's picture is the letterbox and the subtitle ([`GameUi::paint`]).
        if self.cutscene.is_none() {
            self.ensure_busts(scale);
            crate::perf_probe::lap("hf_busts");
            self.ensure_npc_pic(scale);
            crate::perf_probe::lap("hf_npc");
            self.ensure_control_group_pics(scale);
            crate::perf_probe::lap("hf_groups");
            self.ensure_hero_button_pics(scale);
            crate::perf_probe::lap("hf_hero_buttons");
            self.ensure_inventory_hero(scale);
            crate::perf_probe::lap("hf_inventory");
            self.ensure_backdrop(viewport, scale);
            crate::perf_probe::lap("hf_backdrop");
        }
        let mut surface = Surface::new(w, h).ok()?;
        let fonts = self.hud_fonts.as_ref().map_or(&self.fonts, |(_, f)| f);
        let scene = self.hud_scene(world, hero);
        crate::perf_probe::lap("hf_scene");
        let mode = PaintMode { use_backdrop };
        let painted = self.paint(&mut surface, fonts, scale, &scene, ctx, mode);
        crate::perf_probe::lap("hf_paint");
        Some((surface.into_frame(), painted))
    }

    /// Check the kept picture against a full repaint (the self-check of the partial repaints,
    /// `OPENFORCE_HUD_VERIFY` and the smoke's pointer sweep): the number of pixels that differ is
    /// added to [`GameUi::hud_mismatches`]. `damage` and `repainted` are the boxes and the zone
    /// names this frame repainted, so a mismatch no key repainted can name the zone it lies in.
    pub(super) fn verify_hud(
        &mut self,
        viewport: (u32, u32),
        ctx: &PaintCtx<'_>,
        world: &World,
        hero: u16,
        damage: &[Rect],
        repainted: &[&'static str],
    ) {
        let Some((fresh, _)) = self.fresh_frame(viewport, ctx, world, hero, false) else {
            return;
        };
        let Some(cache) = self.cache.as_ref() else {
            return;
        };
        let kept = &cache.frame;
        let differing = kept
            .rgba8
            .as_chunks::<4>()
            .0
            .iter()
            .zip(fresh.rgba8.as_chunks::<4>().0.iter())
            .enumerate()
            .filter(|(_, (a, b))| a != b)
            .map(|(i, _)| i)
            .collect::<Vec<_>>();
        if let Some(first) = differing.first() {
            let w = kept.width.max(1) as usize;
            let (mut x0, mut y0) = (usize::MAX, usize::MAX);
            let (mut x1, mut y1) = (0usize, 0usize);
            for i in &differing {
                let (x, y) = (i % w, i / w);
                x0 = x0.min(x);
                y0 = y0.min(y);
                x1 = x1.max(x + 1);
                y1 = y1.max(y + 1);
            }
            let firsts: Vec<(usize, usize)> =
                differing.iter().take(8).map(|i| (i % w, i / w)).collect();
            // `OPENFORCE_HUD_VERIFY_DUMP=<dir>`: the kept and the fresh picture of the first
            // mismatch, to look at (menuperf-r59).
            if let Some(dir) = std::env::var_os("OPENFORCE_HUD_VERIFY_DUMP") {
                let dir = std::path::PathBuf::from(dir);
                // The first mismatch of each differing box, twelve boxes at most
                // (kept_X_Y_WxH.png / fresh_X_Y_WxH.png): a mismatch that repeats every frame
                // does not hide the others.
                let _ = std::fs::create_dir_all(&dir);
                let name = format!("{x0}_{y0}_{}x{}.png", x1 - x0, y1 - y0);
                let dumped = std::fs::read_dir(&dir).map_or(0, |d| d.count()) / 2;
                if dumped < 12 && !dir.join(format!("kept_{name}")).exists() {
                    let _ = sf_render::write_png(&dir.join(format!("kept_{name}")), kept);
                    let _ = sf_render::write_png(&dir.join(format!("fresh_{name}")), &fresh);
                }
            }
            eprintln!(
                "spellforce: HUD self-check: menu {} pics_rev {} bust_diff {:?} hero_step {} avatar_step {} bust_step {}",
                self.menu_key().is_some(),
                self.pics_rev,
                self.bust_diff.map(|b| (b.x, b.y, b.w, b.h)),
                self.hero_step,
                self.avatar_step,
                self.bust_step
            );
            let mismatch = Rect::new(
                i32::try_from(x0).unwrap_or(0),
                i32::try_from(y0).unwrap_or(0),
                u32::try_from(x1 - x0).unwrap_or(0),
                u32::try_from(y1 - y0).unwrap_or(0),
            );
            eprintln!(
                "spellforce: HUD self-check: {} pixels differ from a full repaint, first at ({}, {}), box {}x{} at ({}, {}), kept {:?} fresh {:?}, first pixels {:?}",
                differing.len(),
                first % w,
                first / w,
                x1 - x0,
                y1 - y0,
                x0,
                y0,
                kept.rgba8.get(first * 4..first * 4 + 4),
                fresh.rgba8.get(first * 4..first * 4 + 4),
                firsts
            );
            // The debug-only check: name the zone the wrong box lies in and that no key
            // repainted, which points at the key that missed the change rather than at a count.
            self.note_mismatch_zone(viewport, mismatch, damage, repainted);
            self.hud_mismatches += differing.len() as u64;
            note_mismatch(differing.len() as u64);
        }
    }

    /// `OPENFORCE_HUD_VERIFY` / the sweep: say which zones a mismatch box lies in, what this
    /// frame repainted, and which of those zones no damage covered - the zone whose key missed a
    /// change. Printed with the self-check only.
    fn note_mismatch_zone(
        &self,
        viewport: (u32, u32),
        mismatch: Rect,
        damage: &[Rect],
        repainted: &[&'static str],
    ) {
        let scale = UiScale::filling(viewport.0, viewport.1);
        let zone = sf_ui::hud::HudZones::new(scale);
        let mut zones: Vec<(String, Rect)> = vec![
            ("clock".to_string(), zone.clock),
            ("xp".to_string(), zone.xp),
            ("minimap".to_string(), zone.minimap),
            ("notice".to_string(), zone.notice),
            ("info text".to_string(), zone.info),
            ("detail".to_string(), zone.detail),
            ("avatar".to_string(), zone.avatar),
            ("strip".to_string(), zone.strip),
            ("panel".to_string(), zone.panel),
            ("dialog text".to_string(), zone.dialog_text),
            ("build row".to_string(), zone.build_row),
            ("selection".to_string(), zone.selection),
            ("monument bar".to_string(), zone.rts_queue_bar),
        ];
        for (i, rect) in zone.bars.iter().enumerate() {
            zones.push((format!("bars {i}"), *rect));
        }
        for (i, rect) in zone.resource.iter().enumerate() {
            zones.push((format!("resource {i}"), *rect));
        }
        for (i, rect) in zone.command.iter().enumerate() {
            zones.push((format!("command slot {i}"), *rect));
        }
        // The titled detail view's band is derived, not a field of the zone table (A1).
        if let Some(band) = self
            .rts_view
            .detail_band(sf_ui::rtspanel::RtsView::detail_line(&self.fonts))
        {
            let (x, y, w, h) = band.band;
            zones.push(("detail band".to_string(), Rect::new(x, y, w, h)));
            if let Some((x, y, w, h)) = band.bar {
                zones.push(("construction bar".to_string(), Rect::new(x, y, w, h)));
            }
        }
        let inside = |r: &Rect| {
            mismatch.x >= r.x
                && mismatch.y >= r.y
                && mismatch.x + mismatch.w as i32 <= r.x + r.w as i32
                && mismatch.y + mismatch.h as i32 <= r.y + r.h as i32
        };
        let overlaps = |r: &Rect| hud_minimap::overlaps(*r, mismatch);
        let covered = damage.iter().any(|d| {
            mismatch.x >= d.x
                && mismatch.y >= d.y
                && mismatch.x + mismatch.w as i32 <= d.x + d.w as i32
                && mismatch.y + mismatch.h as i32 <= d.y + d.h as i32
        });
        let names = |pick: &dyn Fn(&Rect) -> bool| -> Vec<&str> {
            zones
                .iter()
                .filter(|(_, r)| pick(r))
                .map(|(n, _)| n.as_str())
                .collect()
        };
        eprintln!(
            "spellforce: HUD self-check: the box lies in zones {:?} (wholly in {:?}); this frame repainted {:?}; damage covers it: {covered}; no key repainted {:?}",
            names(&overlaps),
            names(&inside),
            repainted,
            if covered {
                Vec::new()
            } else {
                names(&overlaps)
            }
        );
    }

    /// The smoke's self-check of the partial repaints: sweep the pointer over the window, change
    /// the notice, the camera mark and the fog, open and close the inventory and the quest book,
    /// hover the quest book's steps, hold a monument's window with its queue and its production
    /// bar, hold a titled building's band, run a dialog, and compare every kept picture with a
    /// full repaint. Returns the frames checked, the pixels that differ, and (from a second
    /// sweep without the check) the mean and worst frame time in milliseconds of each stage. The
    /// result is also kept for the probe (`hud.sweep`, so a scenario can gate on it).
    pub fn sweep_hud(&mut self, viewport: (u32, u32), world: &World, hero: u16) -> HudSweep {
        self.clear_cache();
        let timed = self.sweep_pass(viewport, world, hero, false);
        self.clear_cache();
        let before = self.hud_mismatches;
        let checked = self.sweep_pass(viewport, world, hero, true);
        let sweep = HudSweep {
            frames: checked.iter().map(|s| s.frames).sum(),
            mismatches: self.hud_mismatches - before,
            stages: timed,
            quest_hover_frames: std::mem::take(&mut self.sweep_hovers),
        };
        super::hud_cache::note_sweep(sweep.mismatches, sweep.frames, sweep.quest_hover_frames);
        sweep
    }

    /// One sweep of [`GameUi::sweep_hud`]: the timing of each stage.
    pub(super) fn sweep_pass(
        &mut self,
        viewport: (u32, u32),
        world: &World,
        hero: u16,
        verify: bool,
    ) -> Vec<SweepStage> {
        const STAGES: [&str; 6] = [
            "controls and minimap",
            "with a notice",
            "inventory open",
            "quest book open (steps hovered)",
            "monument window",
            "dialog running",
        ];
        let (w, h) = (viewport.0.max(1) as f32, viewport.1.max(1) as f32);
        let was = std::mem::replace(&mut self.hud_verify, verify);
        let mut stages = Vec::new();
        let mut stage = SweepStage::new(STAGES[0]);
        let look = |ui: &mut GameUi, stage: &mut SweepStage| {
            let started = std::time::Instant::now();
            ui.hud_layer(viewport, world, hero);
            stage.add(started.elapsed().as_secs_f64() * 1000.0);
        };
        look(self, &mut stage);
        for (pass, name) in STAGES.iter().enumerate() {
            if pass > 0 {
                stages.push(std::mem::replace(&mut stage, SweepStage::new(name)));
            }
            match pass {
                1 => self.set_notice("Sweep notice"),
                2 => {
                    self.toggle_inventory();
                    self.set_camera_mark(Some(sf_ui::CameraMark::north_at(120, 140)));
                }
                3 => self.open_questbook(),
                4 => {
                    // The monument window: its queue's faces, its production bar (A2) and the
                    // command row's claim places (A6) - a view that differs with every step.
                    self.set_rts_view(sweep_rts_view(1));
                }
                5 => {
                    // A dialog runs: the dialog art, no controls in the bottom panel.
                    self.set_rts_view(sf_ui::rtspanel::RtsView::default());
                    self.toggle_inventory();
                    self.hud.set_dialog(true);
                    self.clear_cache();
                }
                _ => {}
            }
            for iy in 0..19u32 {
                for ix in 0..31u32 {
                    // A zig-zag so a move crosses controls from both sides.
                    let ix = if iy % 2 == 0 { ix } else { 30 - ix };
                    let at = ((ix as f32 + 0.5) / 31.0 * w, (iy as f32 + 0.5) / 19.0 * h);
                    self.pointer_move(viewport, Some(at));
                    if (ix + iy) % 7 == 0 {
                        self.set_camera_mark(Some(sf_ui::CameraMark::north_at(
                            100 + ix as u16,
                            100 + iy as u16,
                        )));
                    }
                    if (ix + iy) % 5 == 0 {
                        // The stock, a unit dot and the RTS panel change under the pointer. The
                        // monument stage holds a monument view (the queue and its bar, A2).
                        self.sweep_tweak += 1;
                        let n = if pass == 4 {
                            self.sweep_tweak.saturating_mul(3).saturating_add(1)
                        } else {
                            self.sweep_tweak
                        };
                        self.set_rts_view(sweep_rts_view(n));
                    }
                    look(self, &mut stage);
                    if verify && self.window_hover().is_some() {
                        self.sweep_hovers += 1;
                    }
                }
            }
        }
        self.hud.set_dialog(false);
        self.sweep_tweak = 0;
        self.set_rts_view(sf_ui::rtspanel::RtsView::default());
        // The sweep opened the inventory on the quest book: close it again, so a scenario that
        // runs the sweep as a fixture finds the HUD it had.
        if self.inventory_open {
            self.toggle_inventory();
        }
        self.clear_cache();
        self.pointer_move(viewport, None);
        look(self, &mut stage);
        stages.push(stage);
        self.hud_verify = was;
        stages
    }

    /// A hash of what the selection shows: the figure, its bust's slot, the name and level, the
    /// status icons and the player's rune power. Never [`SEL_STALE`].
    pub(super) fn sel_key(&self, state: &HudState) -> u64 {
        hash_of(&(
            self.selected,
            self.sel_bust.as_ref().map(|(s, _)| *s),
            state.name.as_str(),
            state.level,
            &state.buffs,
            &state.debuffs,
            // The define tabs' face (`draw_control_groups`) follows it.
            state.nothing_selected,
            // The percent beside the portrait is the **player's** rune power (UI-01-148): it
            // moves when a monument or a worker is built or lost while the selection stands
            // still, and nothing else in the picture did (A3).
            state.rune_power,
        ))
        .min(SEL_STALE - 1)
    }

    /// Whether a change of the selection repaints the whole picture: while a cutscene or the
    /// abandon confirm is up, the detail view is not the only thing the selection reaches. An
    /// open window (UI-TREE-17) and a running dialog (O5-43) are not among them any more: their
    /// own keys repaint their rectangles, and the selection's zones are painted under them as a
    /// full paint draws them.
    pub(super) fn selection_repaints_all(&self) -> bool {
        self.cutscene.is_some() || self.confirm.is_some()
    }

    /// The selection changed in a way [`GameUi::sel_key`] does not see (its bust was replaced
    /// under the same slot): the next frame repaints the selection's zones.
    pub(super) fn invalidate_selection(&mut self) {
        // A new selection's first picture repaints the whole detail zone: the box the last
        // selection's pictures differed in (`bust_diff`) does not cover it.
        self.bust_whole = true;
        self.menu_under = None;
        if self.selection_repaints_all() {
            self.clear_cache();
        } else if let Some(cache) = self.cache.as_mut() {
            cache.sel = SEL_STALE;
        }
    }

    /// The command panel (the selection area and the command slots) repaints on the next frame:
    /// the formation buttons and the spell row follow the selection (PERF-01-70).
    pub(super) fn invalidate_panel(&mut self) {
        self.menu_under = None;
        if self.selection_repaints_all() {
            self.clear_cache();
            return;
        }
        if let Some(cache) = self.cache.as_mut() {
            let zone =
                sf_ui::hud::HudZones::new(UiScale::filling(cache.viewport.0, cache.viewport.1));
            cache.pending.push(zone.selection);
            cache.pending.extend(zone.command);
            // The quick spell bar is listed with the spell row (`refresh_spell_bar`) and emptied
            // with it (`Hud::clear_spells`): its columns repaint too (O5-11: a hero selected again
            // after a unit showed its bar empty until some other repaint reached it).
            cache.pending.extend(zone.quick_bar);
        }
    }

    /// Boxes (canvas areas grown by margin) a change left to repaint on the next frame: the
    /// control group and hero buttons (PERF-01-70). The kept picture from before an open menu is
    /// not trusted for them.
    pub(super) fn invalidate_areas(
        &mut self,
        areas: impl IntoIterator<Item = sf_ui::hud::Area>,
        margin: i32,
    ) {
        self.menu_under = None;
        if self.selection_repaints_all() {
            self.clear_cache();
            return;
        }
        if let Some(cache) = self.cache.as_mut() {
            let scale = UiScale::filling(cache.viewport.0, cache.viewport.1);
            cache
                .pending
                .extend(areas.into_iter().map(|a| surface_rect(a, margin, scale)));
        }
    }

    /// Boxes a change left to repaint on the next frame (O5-43): the part of the HUD the change
    /// reaches, so the caller never drops the kept picture. A box set that covers most of the
    /// picture is painted whole by the frame's own rule, and every partial repaint replays the
    /// whole paint under its clip, so its pixels are a full repaint's.
    pub(super) fn damage_zones(&mut self, what: impl FnOnce(&sf_ui::hud::HudZones) -> Vec<Rect>) {
        self.menu_under = None;
        let Some(viewport) = self.cache.as_ref().map(|c| c.viewport) else {
            return;
        };
        let zone = sf_ui::hud::HudZones::new(UiScale::filling(viewport.0, viewport.1));
        let boxes = what(&zone);
        if let Some(cache) = self.cache.as_mut() {
            cache.pending.extend(boxes);
        }
    }

    /// Everything that repaints the whole HUD picture when it changes: what is not a zone of its
    /// own (those are in [`ZoneKeys`]) and not the pointer (which repaints the control it
    /// entered, the tooltip and the window it moves over).
    pub(super) fn full_key(&self, viewport: (u32, u32), ctx: &PaintCtx<'_>) -> u64 {
        let PaintCtx { state, .. } = *ctx;
        let mut hasher = std::collections::hash_map::DefaultHasher::new();
        (
            // The armed spell slot's frame is part of the panel's marks ([`ZoneInput::press`]).
            (viewport, self.hud.formation()),
            // The selection (the figure shown, its bust's slot, its name and level, the
            // portrait's status icons UI-01-81) is a zone of its own while the plain HUD is up
            // ([`GameUi::sel_key`], PERF-01-70): a new selection repaints the detail view and the
            // command panel, 8.3 M texels less at 4K. Under a dialog, a cutscene or a confirm box
            // it still repaints the whole picture. A running dialog's own words are a zone too
            // ([`ZoneInput::dialog`], O5-43): a turn repaints the dialog's part of the panel.
            self.selection_repaints_all().then(|| self.sel_key(state)),
            // The windows (inventory, loot, merchant) are a key of their own, [`GameUi::windows_key`]:
            // a change repaints their rectangles (UI-TREE-17).
            // The Abandon confirm lays its veil over the whole picture (UI-01-118).
            // The pause banner lies over the whole picture too.
            (hash_of(&self.confirm), state.paused),
            // The game menu is a zone of its own ([`ZoneKeys::menu`]): its page, hover and
            // values repaint the options window's rectangle, not the whole picture.
            // A cutscene's picture is the letterbox alone: the slide's next step and a new
            // subtitle line repaint the boxes they cover ([`GameUi::cutscene_layer`]); only
            // entering and leaving it - a new picture altogether - is part of the key.
            self.cutscene.is_some(),
        )
            .hash(&mut hasher);
        hasher.finish()
    }

    /// The keys of the HUD's parts that the world's state does not carry (O5-43): the map's own
    /// picture, the command strip, the presses the panel shows and the running dialog's words.
    pub(super) fn zone_input(&self, ctx: &PaintCtx<'_>) -> ZoneInput {
        let mut dialog = None;
        if self.hud.dialog_mode() {
            // The dialog's options are hashed in place: no list is built per frame.
            let mut h = std::collections::hash_map::DefaultHasher::new();
            use std::hash::Hash;
            (
                ctx.view.text.as_str(),
                ctx.view.colour,
                ctx.hover,
                ctx.view.speaker.is_some(),
                self.speaker_name.as_str(),
            )
                .hash(&mut h);
            for option in &ctx.view.options {
                (option.line.text.as_str(), option.line.colour).hash(&mut h);
            }
            dialog = Some(h.finish());
        }
        ZoneInput {
            minimap_picture: self.hud.minimap_rev(),
            strip: hash_of(&self.strip_state),
            // The command row's pressed face is drawn only while the pointer still holds that
            // button (`held` in [`GameUi::draw_rts`]): dragging off with the button down ends the
            // pressed look, and that pointer move repaints nothing else. Hash the face that is
            // drawn, not the press alone (A5).
            press: hash_of(&(
                self.rts_press.filter(|i| {
                    self.pointer.and_then(|(x, y)| self.rts_view.hit(x, y)) == Some(*i)
                }),
                self.portrait_press,
                self.armed_slot,
            )),
            dialog,
        }
    }

    /// What the windows show (UI-TREE-17): the inventory window with its page, tab, chosen row, held
    /// item and the quest data, the loot list, the merchant's deal and window state, and the count of
    /// window interactions the rest does not see ([`GameUi::touch_windows`]). A held item follows the
    /// pointer, so the pointer is part of it then. A change repaints the windows' rectangles
    /// ([`GameUi::windows_damage`]), never the whole picture.
    pub(super) fn windows_key(&self, ctx: &PaintCtx<'_>) -> u64 {
        let held = self
            .window
            .as_ref()
            .filter(|_| self.inventory_open)
            .is_some_and(|w| w.state_key().6);
        let mut hasher = std::collections::hash_map::DefaultHasher::new();
        (
            ctx.char_view,
            ctx.loot,
            self.inventory_open.then(|| {
                (
                    self.window.as_ref().map(|w| {
                        let (page, left, book, plan, race, _, held) = w.state_key();
                        (
                            w.page(),
                            w.tab(),
                            w.chosen(),
                            page,
                            left,
                            book,
                            plan,
                            race,
                            held,
                        )
                    }),
                    &self.quest_data,
                )
            }),
            held.then_some(self.pointer),
            self.trade_key(),
            self.windows_epoch,
            // The bind-point travel window is drawn into the HUD's picture (CAMPAIGN-01-14): its
            // rows, its chosen row and its scroll are part of the windows' key (O5-43).
            self.travel.state_key(),
            // The global build menu and its button (UI-01-52) lie over the picture where no
            // zone of the bottom panel reaches (the menu at the top right): what they show is a
            // key of its own, and a change repaints where they were and where they are.
            self.build_key(),
        )
            .hash(&mut hasher);
        hasher.finish()
    }

    /// What the global build menu button and the open menu show, whatever the pointer does: the
    /// view (entries, chosen plan, scroll, queue), the art, the button and its place (the occupied
    /// worker slot moves it). A change repaints [`GameUi::build_extent`] (REGRESS hudreg19: the
    /// menu opened with the panel's box only and showed a few pieces of itself in the window).
    /// What follows the pointer is [`GameUi::build_pointer`].
    fn build_key(&self) -> u64 {
        hash_of(&(
            // The view hashes itself: the debug formatting built a string every frame the menu
            // was open (B2).
            self.build_menu.as_ref().map(hash_of),
            self.build_menu_art.is_some(),
            self.hud.build_button_shown(),
            self.hud.build_button_area(),
        ))
    }

    /// The build menu's look that follows the pointer, as [`GameUi::draw_rts`] draws it. The
    /// pager's arrows have no hover face.
    fn build_pointer(&self) -> BuildPointer {
        let menu = self.build_menu.as_ref();
        let plan = self
            .pointer
            .and_then(|(x, y)| menu.and_then(|m| m.hit(x, y)));
        BuildPointer {
            plan,
            pressed: self.build_press.filter(|i| plan == Some(*i)),
            place: self.queue_slot_under_pointer(),
            button: (
                self.pointer.is_some_and(|(x, y)| self.hud.build_at(x, y)),
                self.hud.build_down(),
            ),
        }
    }

    /// The boxes (surface pixels) that differ between two states of the pointer over the same
    /// menu.
    fn build_pointer_damage(
        &self,
        was: BuildPointer,
        now: BuildPointer,
        scale: UiScale,
    ) -> Vec<Rect> {
        let mut areas = Vec::new();
        if was.button != now.button && self.hud.build_button_shown() {
            areas.push(self.hud.build_button_area());
        }
        if let Some(menu) = self.build_menu.as_ref() {
            if was.pressed != now.pressed {
                areas.extend(
                    [was.pressed, now.pressed]
                        .into_iter()
                        .flatten()
                        .filter_map(|i| menu.entry_area_at(i)),
                );
            }
            if was.place != now.place {
                areas.extend(
                    [was.place, now.place]
                        .into_iter()
                        .flatten()
                        .filter_map(|i| menu.queue_slot_area(i)),
                );
            }
            if (was.plan, was.place) != (now.plan, now.place) {
                areas.push(menu.footer_area());
            }
        }
        areas
            .into_iter()
            .map(|a| surface_rect(a, 4, scale))
            .collect()
    }

    /// The boxes (surface pixels) the build menu's button and the open menu cover.
    fn build_extent(&self, scale: UiScale) -> Vec<Rect> {
        let mut out = Vec::new();
        if self.hud.build_button_shown() {
            out.push(surface_rect(self.hud.build_button_area(), 4, scale));
        }
        if let Some(menu) = self.build_menu.as_ref() {
            out.push(surface_rect(menu.area(), 4, scale));
            // A footer line longer than the panel is written past its edge.
            out.push(surface_rect(menu.footer_area(), 4, scale));
        }
        out
    }

    /// The boxes the build menu's button and its open menu cover, owed to the next frame's
    /// repaint (an art set that changes what they draw, B5).
    pub(super) fn damage_build_extent(&mut self) {
        self.menu_under = None;
        let Some(viewport) = self.cache.as_ref().map(|c| c.viewport) else {
            return;
        };
        let scale = UiScale::filling(viewport.0, viewport.1);
        let boxes = self.build_extent(scale);
        if let Some(cache) = self.cache.as_mut() {
            cache.pending.extend(boxes);
        }
    }

    /// One more window interaction whose effect the windows' key does not carry (a press, a release
    /// or a wheel step on a window changes its look): the next frame repaints the windows' rectangles.
    pub(super) fn touch_windows(&mut self) {
        self.windows_epoch += 1;
    }

    /// The rectangles (surface pixels) the windows cover now: the inventory / merchant window's
    /// frame and the loot strip, each grown by the frame's margin so a repaint under it keeps the
    /// window's own painted rectangle whole (`CharWindow::draw`), and the held item's box. The
    /// next change of the windows' key repaints these (where the windows were) and the new ones.
    pub(super) fn windows_extent(&self, scale: UiScale) -> Vec<Rect> {
        let mut out = Vec::new();
        if self.inventory_open || self.trade_overlays_hud() {
            out.push(surface_rect(sf_ui::charwin::window_area(), 8, scale));
        }
        if self.loot_open() {
            out.push(surface_rect(sf_ui::charwin::LOOT_AREA, 8, scale));
        }
        if self.travel.is_open() {
            out.push(surface_rect(self.travel.area(), 8, scale));
        }
        out.extend(self.build_extent(scale));
        // A held item follows the pointer, out of the window onto the HUD: the box it is drawn in.
        let held = self
            .window
            .as_ref()
            .filter(|_| self.inventory_open)
            .is_some_and(|w| w.state_key().6);
        if let (true, Some(at)) = (held, self.pointer) {
            out.push(surface_rect((at.0 - 28, at.1 - 28, 56, 56), 4, scale));
        }
        out
    }

    /// What the HUD draws besides its numbers: the fog and the two busts.
    pub(super) fn hud_scene(&self, world: &World, hero: u16) -> HudScene<'_> {
        HudScene {
            fog: self.fog.as_ref().map(|f| f as &_),
            multi_busts: self.portrait_busts(),
            group_busts: self.group_busts_for_scene(),
            hero_busts: self.hero_busts_for_scene(),
            avatar_bust: self.busts.as_ref().map(|(_, a, _, _)| a),
            // The detail view shows the selected figure's bust, or the hero's while the hero is
            // the one shown (UI-01-34).
            detail_bust: match self.selected_other(world, hero) {
                Some(slot) => self
                    .sel_pic
                    .as_ref()
                    .filter(|(s, _, _)| *s == slot)
                    .map(|(_, _, pic)| pic),
                None if self.selected == Some(hero) => self.busts.as_ref().map(|(_, _, _, d)| d),
                None => None,
            },
            dialog_open: self.hud.dialog_mode(),
            dialog_hero_bust: self.dialog_hero_pic.as_ref().map(|(_, pic)| pic),
            npc_bust: self.npc_pic.as_ref().map(|(_, pic)| pic),
        }
    }

    /// The box the detail bust's last pictures differ in (bust pixels, from the window's
    /// origin), mapped into the surface: a partial repaint of the zone covers it instead of
    /// the whole zone. The zone itself when no box is known (a first picture, a new
    /// selection, a multi-selection cell).
    pub(super) fn bust_zone_damage(&self, scale: UiScale, zone: Rect) -> Rect {
        if self.bust_whole {
            return zone;
        }
        match self.bust_diff {
            Some(box_) => {
                let (win_x, win_y, _, _) = self.hud.window_px(FrameWindow::Detail, scale);
                Rect::new(win_x + box_.x, win_y + box_.y, box_.w, box_.h).intersection(zone)
            }
            None => zone,
        }
    }

    /// A HUD face (`index`, as the HUD loads it) for a window `height` pixels high: the world's
    /// damage numbers are set in one, so they match the HUD text.
    pub fn hud_face(&mut self, height: u32, index: u8) -> Option<&sf_render::hud::FontAtlas> {
        self.ensure_hud_fonts(height);
        self.hud_fonts.as_ref().and_then(|(_, set)| set.get(index))
    }

    /// The damage numbers' face (`index`) and the outlined one of the names over the world, for a
    /// window `height` pixels high.
    pub fn world_faces(
        &mut self,
        height: u32,
        index: u8,
    ) -> (
        Option<&sf_render::hud::FontAtlas>,
        Option<&sf_render::hud::FontAtlas>,
    ) {
        self.ensure_hud_fonts(height);
        self.hud_fonts
            .as_ref()
            .map_or((None, None), |(_, set)| (set.get(index), set.label()))
    }

    /// The HUD faces for a window of this height, loaded on the first need.
    pub(super) fn ensure_hud_fonts(&mut self, height: u32) {
        let want = sf_ui::text::face_stem(8, height);
        let have = self
            .hud_fonts
            .as_ref()
            .map(|(h, _)| sf_ui::text::face_stem(8, *h));
        if have.as_ref() != Some(&want) || self.hud_fonts.is_none() {
            if let Some(set) = self.font_source.as_ref().and_then(|f| f(height)) {
                self.hud_fonts = Some((height, set));
            }
        }
    }

    /// The panel backgrounds as they paint on an empty surface of this size, kept for the
    /// current dialog mode: a repaint copies them back instead of sampling the art again. At 4K
    /// the sampling is most of what a repaint costs.
    pub(super) fn ensure_backdrop(&mut self, viewport: (u32, u32), scale: UiScale) {
        let dialog = self.hud.dialog_mode();
        self.backdrops.retain(|b| b.size == viewport);
        if self
            .backdrops
            .iter()
            .any(|b| b.size == viewport && b.dialog == dialog)
        {
            return;
        }
        if let Ok(mut surface) = Surface::new(viewport.0, viewport.1) {
            self.hud.draw_backgrounds(&mut surface, scale);
            self.backdrops.push(Backdrop {
                size: viewport,
                dialog,
                surface,
            });
        }
    }

    /// Paint the HUD and the windows over it onto `surface` (cleared where it is painted), in
    /// the order the picture is made in. `track_window` measures the windows' extent.
    pub(super) fn paint(
        &self,
        surface: &mut Surface,
        fonts: &FontSet,
        scale: UiScale,
        scene: &HudScene<'_>,
        ctx: &PaintCtx<'_>,
        mode: PaintMode,
    ) -> PaintOut {
        // A cutscene: the letterbox and the subtitle instead of the HUD (CUTSCENE-01-03).
        // Drawn at the window's own resolution with the window's faces (J10), not on a
        // 1024x768 canvas that is then bilinearly downscaled (which smeared the subtitle at
        // low windows). The screen's own boxes say where it paints; a repaint clips to them.
        if let Some(screen) = self.cutscene.as_ref() {
            let portrait = self.cutscene_portrait_surface();
            screen.draw_scaled(surface, fonts, scale, ctx.tick, portrait);
            return PaintOut::default();
        }
        let PaintCtx {
            state,
            view,
            hover,
            char_view,
            loot,
            ..
        } = *ctx;
        let dialog = self.hud.dialog_mode();
        let size = (surface.width(), surface.height());
        let mut sp = sf_ui::spans::Spans::new(
            "paint",
            &[
                "backdrop",
                "foreground",
                "rts",
                "windows",
                "tooltip",
                "cursor",
            ],
        );
        {
            let (x0, y0, x1, y1) = surface.draw_bounds();
            if x0 <= 0 && y0 <= 0 && x1 >= size.0 as i32 && y1 >= size.1 as i32 {
                sp.once();
            }
        }
        match self
            .backdrops
            .iter()
            .find(|b| b.size == size && b.dialog == dialog)
            .filter(|_| mode.use_backdrop)
        {
            Some(b) => surface.copy_from(&b.surface),
            None => {
                self.hud.draw_backgrounds(surface, scale);
            }
        }
        sp.lap(0);
        self.hud
            .draw_foreground(surface, fonts, scale, state, scene);
        sp.lap(1);
        if !self.hud.dialog_mode() {
            let mut paint = sf_ui::Paint::filling(surface, &self.fonts, fonts)
                .with_small_pictures(self.hud.small_pictures());
            self.draw_rts(&mut paint);
        }
        sp.lap(2);
        // The dialog text is drawn at the window's size with the window's face sheet (UI-01-36),
        // over the HUD's dialog panel.
        if self.hud.dialog_mode() {
            sf_ui::dialog::draw_dialog_scaled(
                surface,
                fonts,
                scale,
                view,
                hover,
                &self.dialog_words,
            );
            sf_ui::dialog::draw_dialog_labels(
                surface,
                fonts,
                scale,
                view,
                &self.dialog_words,
                &self.speaker_name,
            );
        }
        // The inventory window and the loot window are drawn at the window's size, so their
        // text is sharp at any size.
        // A repaint under a clip that no window reaches draws none of them (UI-TREE-17): the
        // windows are the dearest part of a repaint (40 ms at 4K), and each zone's rectangle
        // paints the whole stack again under its own clip.
        let (cx0, cy0, cx1, cy1) = surface.draw_bounds();
        let reaches_windows = self.windows_extent(scale).iter().any(|r| {
            let (x1, y1) = (
                i64::from(r.x) + i64::from(r.w),
                i64::from(r.y) + i64::from(r.h),
            );
            i64::from(r.x) < i64::from(cx1)
                && i64::from(cx0) < x1
                && i64::from(r.y) < i64::from(cy1)
                && i64::from(cy0) < y1
        });
        if let (true, true, Some(win), Some(char_view)) = (
            reaches_windows,
            self.inventory_open,
            self.window.as_ref(),
            char_view,
        ) {
            win.draw(surface, char_view, &self.quest_data);
        }
        if let (true, Some(win), true) = (reaches_windows, self.window.as_ref(), self.loot_open()) {
            win.draw_loot(surface, loot);
        }
        if reaches_windows {
            self.draw_trade(surface, fonts);
        }
        // The bind-point travel window over the HUD, as the inventory and trade windows are
        // (CAMPAIGN-01-14); the game menu draws above it.
        self.draw_travel_layer(surface, fonts);
        if let Some(ask) = self.confirm.as_ref() {
            let mut paint = sf_ui::Paint::filling(surface, &self.fonts, fonts);
            sf_ui::rtspanel::draw_confirm(&mut paint, ask, self.monument_art.as_ref());
        }
        self.draw_menu(surface, fonts);
        sp.lap(3);
        let tip = self.draw_tooltip(surface, fonts, scale, ctx);
        sp.lap(4);
        // The game's cursor over everything (UI-01-35): the shipped art at the pointer, the
        // picture's own hotspot at the click point.
        self.draw_cursor(surface, scale);
        sp.lap(5);
        PaintOut { tip }
    }

    /// The game's cursor at the pointer, when the play side set a kind and the art loaded.
    pub(super) fn draw_cursor(&self, surface: &mut Surface, scale: UiScale) {
        // The open menu's own picture carries the cursor (it lies over the HUD's).
        if self.menu_gpu_active() {
            return;
        }
        self.draw_cursor_any(surface, scale);
    }

    /// [`GameUi::draw_cursor`] whether or not the GPU menu is up.
    pub(super) fn draw_cursor_any(&self, surface: &mut Surface, scale: UiScale) {
        let Some(kind) = self.cursor_kind.filter(|_| self.software_cursor()) else {
            return;
        };
        let Some((x, y)) = self.cursor_position(scale) else {
            return;
        };
        if let Some(art) = self.cursor_art.as_ref() {
            art.draw(surface, x, y, kind);
        }
    }

    /// The rectangle the drawn cursor covers on the surface (its damage on a move).
    fn cursor_rect(&self, scale: UiScale) -> Option<Rect> {
        if self.menu_gpu_active() {
            return None;
        }
        self.cursor_rect_any(scale)
    }

    /// [`GameUi::cursor_rect`] whether or not the GPU menu is up.
    pub(super) fn cursor_rect_any(&self, scale: UiScale) -> Option<Rect> {
        let kind = self.cursor_kind.filter(|_| self.software_cursor())?;
        let (x, y) = self.cursor_position(scale)?;
        let (rx, ry, w, h) = self.cursor_art.as_ref()?.rect(x, y, kind)?;
        Some(Rect::new(rx, ry, w, h))
    }

    /// Where the cursor draws: the **window** pointer when it is known, so the picture sits
    /// exactly under the OS pointer (the canvas mapping floors; the round-36 lag finding). Falls
    /// back to the canvas pointer mapped onto the surface.
    fn cursor_position(&self, scale: UiScale) -> Option<(i32, i32)> {
        if let Some((x, y)) = self.pointer_window {
            return Some((x.round() as i32, y.round() as i32));
        }
        let (x, y) = self.pointer?;
        Some((scale.x(x), scale.y(y)))
    }
}

static MISMATCH_PIXELS: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);

/// Count pixels a partial repaint got wrong (the self-checks of the HUD and the dialog layer).
pub(super) fn note_mismatch(pixels: u64) {
    MISMATCH_PIXELS.fetch_add(pixels, std::sync::atomic::Ordering::Relaxed);
}

/// The pixels the self-checks found wrong since the process began (the scenario probe
/// `hud.mismatches`), and whether they run (`OPENFORCE_HUD_VERIFY`).
pub fn hud_mismatch_pixels() -> (u64, bool) {
    (
        MISMATCH_PIXELS.load(std::sync::atomic::Ordering::Relaxed),
        std::env::var_os("OPENFORCE_HUD_VERIFY").is_some(),
    )
}
