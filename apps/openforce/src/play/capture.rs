// SPDX-License-Identifier: GPL-3.0-or-later
//! Captures: the offscreen frame, the HUD and the window as PNG.

use super::*;

impl Game {
    /// Draw the HUD and dialog over `backdrop` (an opaque 3D frame) into a PNG: what the player
    /// sees, for captures.
    pub fn capture_hud_png(
        &mut self,
        backdrop: Option<sf_render::gpu::Frame>,
        path: &Path,
    ) -> R<()> {
        let mut canvas = sf_render::hud::Surface::new(1024, 768)?;
        canvas.fill([28, 40, 34, 255]);
        let mut backdrop = backdrop;
        if let (Some(frame), Some(marks)) = (
            backdrop.as_mut(),
            self.marks_overlay((1024, 768), super::marks::SETTLED),
        ) {
            marks.over(frame);
        }
        if let Some(frame) = backdrop {
            let width = (frame.width as usize).max(1);
            for (i, px) in frame.rgba8.as_chunks::<4>().0.iter().enumerate() {
                let [r, g, b, _] = *px;
                let x = u32::try_from(i % width).unwrap_or(u32::MAX);
                let y = u32::try_from(i / width).unwrap_or(u32::MAX);
                // Out-of-canvas texels are dropped by the surface.
                canvas.blend(x, y, [r, g, b, 255]);
            }
        }
        if let Some(ui) = self.ui.as_mut() {
            ui.draw_canvas(&mut canvas, &self.world, self.hero);
        }
        self.lay_devmenu(&mut canvas);
        write_png(path, &canvas.into_frame())
    }

    /// Check the HUD's partial repaints against full repaints while the pointer sweeps a window
    /// of this size (the smoke).
    pub fn hud_selfcheck(&mut self, width: u32, height: u32) -> crate::ingame::HudSweep {
        match self.ui.as_mut() {
            Some(ui) => ui.sweep_hud((width, height), &self.world, self.hero),
            None => crate::ingame::HudSweep {
                frames: 0,
                mismatches: 0,
                stages: Vec::new(),
                quest_hover_frames: 0,
            },
        }
    }

    /// The HUD as the window shows it, laid over `backdrop` (an opaque 3D frame of the same size),
    /// into a PNG: the capture the owner compares with the original.
    pub fn capture_window_png(
        &mut self,
        backdrop: Option<sf_render::gpu::Frame>,
        width: u32,
        height: u32,
        reveal_all: bool,
        path: &Path,
    ) -> R<()> {
        if reveal_all {
            if let Some(ui) = self.ui.as_mut() {
                ui.reveal_all(&mut self.world);
            }
        }
        let mut out = sf_render::hud::Surface::new(width, height)?;
        out.fill([28, 40, 34, 255]);
        self.hover = self.hover_target((width, height));
        let mut backdrop = backdrop;
        if let (Some(frame), Some(marks)) = (
            backdrop.as_mut(),
            self.marks_overlay((width, height), super::marks::SETTLED),
        ) {
            marks.over(frame);
        }
        if let Some(frame) = backdrop {
            let w = (frame.width as usize).max(1);
            for (i, px) in frame.rgba8.as_chunks::<4>().0.iter().enumerate() {
                let x = u32::try_from(i % w).unwrap_or(u32::MAX);
                let y = u32::try_from(i / w).unwrap_or(u32::MAX);
                out.blend(x, y, [px[0], px[1], px[2], 255]);
            }
        }
        let look = (
            self.camera.target[0] / sf_render::std_camera::CELL_SIZE,
            self.camera.target[1] / sf_render::std_camera::CELL_SIZE,
        );
        self.sync_inventory_hero();
        let armed_slot = self.armed_slot();
        let formation = self.formation_ui();
        let spell_states = self.spell_slot_states();
        if let Some(ui) = self.ui.as_mut() {
            ui.set_armed_slot(armed_slot);
            ui.set_formation(formation);
            ui.set_spell_states(&spell_states);
            ui.set_camera_mark(Some(super::camera_mark(&self.camera, look)));
            if let Some(hud) = ui.frame((width, height), &self.world, self.hero) {
                // The HUD frame is premultiplied: colour plus what shows through.
                for (i, px) in hud.rgba8.as_chunks::<4>().0.iter().enumerate() {
                    let x = u32::try_from(i % hud.width as usize).unwrap_or(u32::MAX);
                    let y = u32::try_from(i / hud.width as usize).unwrap_or(u32::MAX);
                    let Some([br, bg, bb, _]) = out.pixel(x, y) else {
                        continue;
                    };
                    let a = u32::from(px[3]);
                    let mix = |s: u8, b: u8| {
                        let v = u32::from(s) + u32::from(b) * (255 - a) / 255;
                        v.min(255) as u8
                    };
                    let [r, g, b, _] = *px;
                    out.blend(x, y, [mix(r, br), mix(g, bg), mix(b, bb), 255]);
                }
            }
        }
        self.lay_devmenu(&mut out);
        write_png(path, &out.into_frame())
    }

    /// Lay the developer menu (when open) over a finished picture: the topmost layer.
    fn lay_devmenu(&mut self, out: &mut sf_render::hud::Surface) {
        let (width, height) = (out.width(), out.height());
        let Some(top) = self.devmenu_overlay((width, height)) else {
            return;
        };
        let top = top.into_frame();
        for (i, px) in top.rgba8.as_chunks::<4>().0.iter().enumerate() {
            if px[3] == 0 {
                continue;
            }
            let x = u32::try_from(i % top.width as usize).unwrap_or(u32::MAX);
            let y = u32::try_from(i / top.width as usize).unwrap_or(u32::MAX);
            out.blend_premultiplied(x, y, *px);
        }
    }

    /// Draw one frame offscreen with the camera centred on the hero: every model figure posed
    /// from its current job, transforms at the figures' cells.
    pub fn offscreen(&mut self, width: u32, height: u32) -> R<Option<sf_render::gpu::Frame>> {
        self.centre_on_hero();
        self.camera.set_viewport(width, height);
        self.camera.update(10.0);
        self.view = self.camera.view(&self.live.heights);
        // A cutscene's or a dialog's camera owns the shot (CUTSCENE-01).
        if let Some(view) = self.directed_view() {
            self.view = view;
        }
        let camera = self.view.render_camera(width, height);
        let mut transforms = self.live.base_transforms.clone();
        // The cut birds (BIRDS-01): placed at the tick, as the window places them.
        let bird_clock = crate::scenario::animation_seconds_at(
            self.started,
            self.sim_tick(),
            0.0,
            self.speed.offset(),
        );
        self.live.bird_transforms(bird_clock, &mut transforms);
        for fig in &self.live.figures {
            let invisible = self.script.as_ref().is_some_and(|s| {
                s.cutscene()
                    .has_effect(fig.index, "SimpleInvis", self.sim_tick())
            });
            let gone = self
                .world
                .figure(fig.index)
                .is_none_or(|f| !is_drawn(&self.drawn_as, fig.index, f));
            if invisible || gone {
                if let Some(slot) = transforms.get_mut(fig.node) {
                    *slot = sf_render::hidden_transform();
                }
                continue;
            }
            if let (Some(f), Some(slot)) = (self.figure(fig.index), transforms.get_mut(fig.node)) {
                let (x, y, z) = interpolated_position(&self.live.heights, f.cell, f.cell, 1.0);
                *slot = if fig.model.is_some() {
                    ground_transform(x, y, z)
                } else {
                    figure_transform(x, y, z)
                };
            }
        }
        let updates = self.pose_updates(0.0, true);
        let effects = self.frame_effects(
            0.0,
            &camera,
            true,
            width.max(1) as f32 / height.max(1) as f32,
            f32::from(crate::scenario::day_fraction(self.sim_tick())) / 65_536.0,
        );
        let art = self.effect_art();
        if let Some(fx) = effects.as_ref() {
            for fig in &self.live.figures {
                if fx.hidden.contains(&fig.index) {
                    if let Some(slot) = transforms.get_mut(fig.node) {
                        *slot = sf_render::hidden_transform();
                    }
                }
            }
        }
        // The figures' rings are part of the scene (UI-01-299), under the same gate
        // as the marks.
        let rings = if self.in_cutscene() || crate::scenario::view().is_some() {
            Vec::new()
        } else {
            self.build_marks((width, height)).scene_rings()
        };
        let pass = art.as_deref().zip(effects.as_ref()).map(|(a, fx)| {
            let mut batch = fx.batch.clone();
            batch.push_rings(&rings, self.view.eye.to_array());
            (a, batch, fx.fades.as_slice())
        });
        sf_render::render_live_offscreen_with(
            &self.live,
            camera,
            &transforms,
            &updates,
            pass,
            width,
            height,
        )
    }
}
