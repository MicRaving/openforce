// SPDX-License-Identifier: GPL-3.0-or-later
//! The figures on screen: where they are drawn ([`FigureMotion`], FIG-JOB-T7), poses and the
//! live-scene sync.

use super::*;

/// The head and the sex a hero is drawn with: the **figure's** own head word and FEMALE flag. The
/// creation copied both from the creature row into the figure record - the head word at +180
/// (0x006B6B30, read back by `GetHead` 0x006B2850) and the record's `Flags` bit 0 (0x006F6082 /
/// 0x0070002E, the routine a hero figure goes through) - so the figure is the source (FIG-STAT-437,
/// -462; r64). The hero record is the fallback for a figure that carries neither (a waiting hero
/// has no figure; an old save's head word may be unset). Head 0 means "none": the shipped head
/// table (chunk 2049) holds the ids 1..32, so nothing is forced onto it (the old `.max(1)` turned
/// an unset head into head 1).
pub(super) fn hero_look(
    figure: &sf_game::Figure,
    record: Option<&sf_game::heroes::HeroRecord>,
) -> sf_render::HeroLook {
    sf_render::HeroLook {
        head: if figure.head != 0 {
            figure.head
        } else {
            record.map_or(0, |r| u16::from(r.head))
        },
        female: figure.has_flag(sf_game::figure::figure_flags::FEMALE)
            || record.is_some_and(|r| r.female()),
    }
}

/// What was last uploaded for a model figure, so an unchanged pose is not uploaded again.
#[derive(Clone, Copy, Debug, Default)]
pub(super) struct PoseState {
    /// The last upload: clip, frame (1/30 s), drawn heading (1/200 rad) and the weight of the
    /// outgoing clip in 1/64 (`u8::MAX` with no crossfade).
    pub(super) uploaded: Option<PoseKey>,
    /// The cloth setting's generation of the last upload ([`sf_render::cloth::generation`]).
    pub(super) cloth_generation: u32,
    /// The offset (metres, renderer x and z) walkers have nudged this corpse by (H9, render only).
    pub(super) nudge: [f32; 2],
    /// The drawn heading: the engine's turn toward the drawn motion or the facing
    /// ([`FigureMotion::heading`], FIG-JOB-T7).
    pub(super) yaw: Option<f32>,
    /// The crossfade between the clips the figure played (the engine's blending table).
    pub(super) fade: sf_render::Crossfade,
    /// The cast's resolve movie's clock across jobs 7 and 138 (FIG-JOB-T4 rule 8).
    pub(super) cast_chain: sf_render::CastChain,
    /// The wall-clock second of the last pose, for the frame time of the ease and the fade.
    pub(super) last_seconds: Option<f32>,
    /// The clip and time of the last pose (the bones an effect hangs on, EFFECT-01-09).
    pub(super) clip: Option<(ClipKind, f32)>,
    /// Everything the last pose was made of: the pick poses the same mesh the frame draws
    /// (INPUT-01-36).
    pub(super) drawn: Option<DrawnPose>,
    /// The sim second the die movie began (r44): it runs at its own speed from there.
    pub(super) death_start: Option<f64>,
    /// Which of its deaths the figure died, chosen when it is first drawn dead: a body does not
    /// jump to another when the setting changes (FIG-JOB-60).
    pub(super) death: Option<u8>,
    /// The fall in the death movie the figure plays, with its variant (H9, ours).
    pub(super) fall: Option<(u8, sf_render::figure_motion::FallWindow)>,
    /// Which variant of a many-variant movie (talk, critical hit) the figure draws, and since
    /// when (0x008AEDD0 picks one each time the movie is selected; vis-fig-r50).
    pub(super) movie: sf_render::MovieChoice,
    /// The idle movie the "nothing" job picked, with the state it was picked in and the movie's
    /// length (FIG-JOB-T4 rule 6): the engine picks when it applies a movie (0x007DBE10) and
    /// keeps it while the job and flags stand until the applied movie has run out its length;
    /// then it picks anew at that moment's step (0x007DC050), so a standing figure changes
    /// between its library's idlespecials.
    pub(super) idle_pick: Option<sf_render::IdlePick>,
    /// The style of the shot the figure draws or releases (0x007DB5F0, draw object +0x131).
    pub(super) shot: Option<sf_render::movie_library::ShotStyle>,
    /// The tick the running hurt movie began: another hit inside job 111 neither restarts it nor
    /// draws another (0x007DC050).
    pub(super) hurt_start: Option<i64>,
}

/// The inputs of one pose, kept to pose the same mesh again for the pick.
#[derive(Clone, Copy, Debug)]
pub(super) struct DrawnPose {
    pub(super) to: (ClipKind, u8, f32),
    pub(super) outgoing: Option<(ClipKind, u8, f32, f32)>,
    pub(super) yaw: f32,
    pub(super) carry: Option<u8>,
    pub(super) rest: sf_render::RestPose,
}

/// Model figures farther than this from the eye keep their last pose. The reach covers the set
/// the renderer actually draws: `gpu.rs` culls a node beyond the fog's far cut
/// (`crate::lighting::fog_end`, RENDER-01-10), which is at most 500 world units in the shipped
/// weather tables plus the camera's own distance to its focus (≤ 45 in the standard camera), so
/// 560 covers every weather. **The engine poses every figure it draws** (`UpdateAnims`
/// 0x007DBE10 runs per drawn figure); a smaller radius left a cutscene's wide shot — and any
/// figure the camera frames from farther than the radius — holding one frame of its clip, or the
/// bind pose where it had never been posed (the owner's round-36 "no animation in cinematics").
pub(super) const POSE_REACH: f32 = 560.0;

/// One figure to pose this frame: its model, its mesh and the pose's inputs.
struct PoseJob<'a> {
    model: &'a sf_render::FigureModel,
    mesh: usize,
    /// The movie, its variant and its time.
    to: (ClipKind, u8, f32),
    outgoing: Option<(ClipKind, u8, f32, f32)>,
    yaw: f32,
    carry: Option<u8>,
    rest: sf_render::RestPose,
}

/// Whether `OPENFORCE_MOVIE_LOG` asks for every movie variant drawn to be printed.
fn movie_log() -> bool {
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ON.get_or_init(|| std::env::var_os("OPENFORCE_MOVIE_LOG").is_some_and(|v| v != "0"))
}

/// The talk movies of a figure the "nothing" job's pick does not reach (round 47, talk-r47
/// item 2; `0x007DB5F0` reads IS_TALKING / CUR_ACTIVE_DIALOG for the talk movies): a speaker
/// plays the talk movie, a dialog's listener the talking idle, the same movies
/// Whether an idle figure's movie pick draws the war idle (lights21): the job flags' WAR bit
/// (0x40), which the pick 0x007DB5F0 reads on the draw job `0x007DAB80` gives **every** idle job -
/// job 42 (WarriorNothing) as well as the civilian job 1. The libraries' `idlewar` holds the
/// weapon upright where the plain `idle` holds it along the hand (-y).
pub(crate) fn war_idle(figure: &sf_game::Figure) -> bool {
    figure.job.flags & sf_render::figure_anim::WAR_MODE != 0
}

/// [`sf_render::nothing_clip`] gives a civilian. `None` keeps the picked clip.
fn talk_clip_override(kind: ClipKind, figure_flags: u32) -> Option<ClipKind> {
    if kind != ClipKind::Idle {
        return None;
    }
    use sf_game::figure::figure_flags;
    if figure_flags & figure_flags::IS_TALKING != 0 {
        Some(ClipKind::Talk)
    } else if figure_flags & figure_flags::CUR_ACTIVE_DIALOG != 0 {
        Some(ClipKind::TalkIdle)
    } else {
        None
    }
}

impl PoseJob<'_> {
    /// The pose for the GPU to skin (perf4-r40, `sf_render::skinning`): the bone palette, not
    /// the vertices. A corpse's rest transform is skinned here on the CPU, as before.
    fn pose(&self) -> MeshUpdate {
        let to = Some(self.to);
        if let Some(pose) =
            self.model
                .skin_pose_variant(to, self.outgoing, self.yaw, self.carry, self.rest)
        {
            return MeshUpdate::skinned(self.mesh, pose);
        }
        MeshUpdate::vertices(
            self.mesh,
            0,
            self.model
                .pose_variant_carry_rest(to, self.outgoing, self.yaw, self.carry, self.rest),
        )
    }
}

/// A pose held back until the window says the figure's node is drawn (ours, perf2-r39;
/// [`sf_render::late_poses`]): the job's inputs, owned, and the upload key it settles.
pub(super) struct LatePose {
    node: usize,
    slot: u16,
    model: usize,
    mesh: usize,
    to: (ClipKind, u8, f32),
    outgoing: Option<(ClipKind, u8, f32, f32)>,
    yaw: f32,
    carry: Option<u8>,
    rest: sf_render::RestPose,
    key: PoseKey,
}

/// What a figure's last upload was posed for: clip and its variant, frame, heading, crossfade
/// weight, carried good and rest pose ([`PoseState::uploaded`]).
pub(super) type PoseKey = ((ClipKind, u8), u32, i32, u8, Option<u8>, i32);

/// Where a settled body lies, as the upload key's number: its slide, its height and its lean, each
/// rounded to 1/2000. The ground under a body may be moved for a building. Bit 29 keeps it apart
/// from a falling body's 60ths of a second, bit 28 is the size's.
fn settled_key(rest: &sf_render::RestPose) -> i32 {
    let parts = [
        rest.slide[0],
        rest.slide[1],
        rest.lift,
        rest.slope[0],
        rest.slope[1],
    ];
    let mixed = parts.iter().fold(0x811C_9DC5_u32, |h, v| {
        let v = (v * 2000.0).round() as i32 as u32;
        (h.rotate_left(5) ^ v).wrapping_mul(0x9E37_79B1)
    });
    (mixed >> 4) as i32 | 1 << 29
}

/// The fewest poses a frame shares out among threads (fewer are posed in place).
const POSE_PARALLEL_MIN: usize = 8;

/// Pose every job, in order (ours, perf-r38). Each pose is a pure function of its job, so a
/// crowd's poses are shared out among the machine's cores in contiguous chunks and joined in
/// the jobs' order: the meshes are exactly those of posing one after another.
fn pose_all_jobs(jobs: &[PoseJob<'_>]) -> Vec<MeshUpdate> {
    if jobs.len() < POSE_PARALLEL_MIN {
        return jobs.iter().map(PoseJob::pose).collect();
    }
    // The persistent pool (perf5-r41, PERF-01 J16-9): small chunks claimed by the workers and
    // the calling thread, results in the jobs' order, a chunk that panicked posed again.
    super::pool::map_ordered(jobs, PoseJob::pose)
}

/// Model figures farther than this from the game camera's target are not splashed into (a step
/// into water shows only near the view, `play/sync.rs`).
pub(super) const POSE_RADIUS: f32 = 110.0;

/// Animation frames per second a pose is quantised to (perf-r47: for every figure - every drawn
/// figure is posed at this rate; the engine poses each drawn figure every frame, `UpdateAnims`
/// 0x007DBE10, and this is above the clips' own 25 keys a second).
pub(super) fn pose_fps() -> f32 {
    sf_render::live::pose_rate()
}

/// How long one tick's sync_figures builds figure nodes before it leaves the rest for the next
/// tick (a spawn of dozens of figures must not be one long frame).
const SYNC_FIGURES_BUDGET: std::time::Duration = std::time::Duration::from_millis(6);

impl Game {
    /// Switch the variety of figures (IMPROVE-C2). The figures on the map were loaded without the
    /// movies of other libraries when it was off: those are made on a thread of their own, and until
    /// they are ready a figure dies its own library's death. The log says how long it took.
    pub(crate) fn set_figure_variety(&self, on: bool) {
        sf_render::figure_look::set_enabled(on);
        let Some(art) = self
            .figure_art()
            .filter(|art| on && art.lacks_carried_clips())
        else {
            return;
        };
        let art = art.detached();
        let make = move || {
            let began = std::time::Instant::now();
            let libraries = art.make_carried_clips();
            eprintln!(
                "spellforce: varied figures: the movies of {libraries} libraries made in {} ms",
                began.elapsed().as_millis()
            );
        };
        if sf_render::frame_tick_budget() > 0 {
            // A scenario's run does not depend on when a thread is done.
            make();
        } else {
            // Without a thread the figures loaded from now on have them.
            let _ = std::thread::Builder::new()
                .name("carried-clips".into())
                .spawn(make);
        }
    }

    /// The effect meshes and layers the renderer's effects pass draws with.
    pub fn effect_art(&self) -> Option<std::sync::Arc<sf_render::effects::EffectArt>> {
        self.effects
            .as_ref()
            .map(|view| crate::effects_view::EffectsView::art(view))
    }

    /// The effects of this frame (EFFECT-01): the sim's records and the scripts' effects at the
    /// tick plus `alpha`, the figures where and as they are drawn (`at_cells`: on their cells,
    /// as the offscreen view draws them).
    pub(super) fn frame_effects(
        &self,
        alpha: f32,
        camera: &sf_render::Camera,
        at_cells: bool,
        aspect: f32,
        day: f32,
    ) -> Option<crate::effects_view::FrameEffects> {
        let view = self.effects.as_ref()?;
        if self.gate_leaf_names.borrow().is_empty() {
            if let Some(script) = &self.script {
                *self.gate_leaf_names.borrow_mut() = script.gate_leaf_names();
            }
        }
        let gate_leaf_names = self.gate_leaf_names.borrow();
        let cloak = &self.fog_cloak;
        let fog_level = (self.world.visibility.is_enabled() && cloak.is_drawn())
            .then_some(|c: Cell| cloak.level(c));
        let figures = self
            .live
            .figures
            .iter()
            .filter_map(|fig| {
                let f = self.figure(fig.index)?;
                // A figure the fog cloaks carries no effect either (FOG-01, `0x007A7020`).
                if !self.drawn(fig.index, f) || !self.seen_by_player(fig.index) {
                    return None;
                }
                let (x, y, z) = if at_cells {
                    interpolated_position(&self.live.heights, f.cell, f.cell, 1.0)
                } else {
                    self.drawn_at(fig.index, f)
                };
                let turn =
                    self.drawn_heading(fig.index, f) - sf_render::figure_model::MESH_FORWARD_YAW;
                let (turn, rest) = anchor_pose(
                    turn,
                    self.poses.get(&fig.index).and_then(|state| state.drawn),
                );
                Some(crate::effects_view::FigureView {
                    slot: fig.index,
                    node: fig.node,
                    at: [x, y, z],
                    turn,
                    model: fig.model.and_then(|m| self.live.models.get(m)),
                    clip: self.poses.get(&fig.index).and_then(|p| p.clip),
                    variant: self
                        .poses
                        .get(&fig.index)
                        .and_then(|p| p.drawn)
                        .map_or(0, |d| d.to.1),
                    rest,
                })
            })
            .collect();
        // The bind bursts' ages (worldfx-r47): the sim ticks since the bind, / 10, so the
        // burst runs `age` seconds into its window whatever clock the frame pins.
        let binds: Vec<(u16, f32)> = self
            .bind_fx
            .iter()
            .map(|(o, since)| {
                (
                    *o,
                    ((self.sim_tick() as f64 - *since).max(0.0) / 10.0) as f32,
                )
            })
            .collect();
        // The scene's own effects (vis-objects2-r50): the rally click's `RallyFade` and the
        // buildings' effect slots.
        // The sim tick plus the frame's fraction, or the cloak freeze's clock while the world
        // still stands on the tick the freeze held (portalfx20).
        let clock = self.effect_clock(alpha);
        let (scene_effects, rally_fades) = self.scene_effects(clock, day);
        let input = crate::effects_view::FrameInput {
            world: &self.world,
            hero: self.hero,
            cutscene: self.script.as_ref().map(ScriptApi::cutscene),
            // The cloak freeze's presentation clock while one holds (the world does not tick,
            // the portal's effect plays on), else the sim tick plus the frame's fraction.
            clock,
            figures,
            chests: self
                .ui
                .as_ref()
                .map(|ui| {
                    // The chest's glow reads the world's own loot store: a chest glows while
                    // it holds something, all the time (LOOT-01-10, the corpses' rule) - not
                    // only once its window has rolled the items into the UI copy, which the
                    // first cut filtered on (r63 item: "chests glow all the time like
                    // corpses").
                    crate::looting::glowing_chests(ui.chests(), &self.world)
                        .into_iter()
                        .filter(|c| self.cloak_shows_object(*c))
                        .collect()
                })
                .unwrap_or_default(),
            heights: &self.live.heights,
            camera,
            aspect,
            day,
            fog_level: fog_level.as_ref().map(|f| f as &dyn Fn(Cell) -> u8),
            // The loot shimmer's option (LOOT-01-10): the original's `Graphic.ShowLoot`, on by
            // default (the settings ctor 0x007B0D10 reads it with fallback 1).
            show_loot: self.settings.int("Graphic", "ShowLoot", 1) != 0,
            binds: &binds,
            scene_effects: &scene_effects,
            building_bones: Some(&self.live.building_bones),
            gate_leaf_names: &gate_leaf_names,
            hits: &self.hit_fx,
            blood: Blood::of(&self.settings),
        };
        crate::perf_probe::lap("effects_figures");
        let mut out = view.frame(&input);
        // The `RallyFade` flags fade on their own nodes (RTS-01-43).
        out.fades.extend(rally_fades);
        crate::perf_probe::lap("effects_eval");
        Some(out)
    }

    /// The scene's own effects at `clock` (sim ticks plus the frame's fraction) and `day`, and
    /// the per-node fades of the rally click's fading flags.
    fn scene_effects(
        &self,
        clock: f64,
        day: f32,
    ) -> (Vec<sf_render::live::SceneEffect>, Vec<(usize, f32)>) {
        let mut effects = Vec::new();
        let mut fades = Vec::new();
        for (k, (cell, since)) in self.rts.rally_fades.iter().enumerate() {
            let age = ((clock - *since as f64).max(0.0) / 10.0) as f32;
            if age >= sf_render::live::RALLY_FADE_SECONDS {
                // Played out; the next tick takes the node away.
                if let Some(node) = self.live.rally.fading_node(*cell) {
                    fades.push((node, sf_render::effects::pack_fade_tint(1.0, [1.0; 3])));
                }
                continue;
            }
            effects.push(sf_render::live::SceneEffect {
                effect: "RallyFade",
                frame: sf_render::live::cell_effect_frame(&self.live.heights, *cell, 0),
                cell: *cell,
                power: 1.0,
                window: Some((age, sf_render::live::RALLY_FADE_SECONDS)),
                key: 0x10_0000 + k as u32,
            });
            if let Some(node) = self.live.rally.fading_node(*cell) {
                let alpha = sf_render::live::rally_fade_alpha(age);
                fades.push((
                    node,
                    sf_render::effects::pack_fade_tint(1.0 - alpha, [1.0; 3]),
                ));
            }
        }
        // The ground click's `Cursor` dust (EFFECT-02-16, 0x007A58F0): the move tool's puff at
        // the clicked cell for its 1.0 s window, at every tier like the original (game
        // feedback, not one of our picture improvements; lead 2026-12-20).
        {
            for (k, (cell, since)) in self.rts.click_dusts.iter().enumerate() {
                let age = ((clock - *since as f64).max(0.0) / 10.0) as f32;
                if age >= sf_render::live::CURSOR_EFFECT_SECONDS {
                    continue;
                }
                effects.push(sf_render::live::SceneEffect {
                    effect: "Cursor",
                    frame: sf_render::live::cell_effect_frame(&self.live.heights, *cell, 0),
                    cell: *cell,
                    power: 1.0,
                    window: Some((age, sf_render::live::CURSOR_EFFECT_SECONDS)),
                    key: 0x20_0000 + k as u32,
                });
            }
        }
        // The buildings' effect slots (RENDER-01-37 item 3): the race lanterns (lit by day
        // and occupancy, power 1 night / 0 day) and the working smoke, at their bones.
        // A pinned hour (the scenario hour step, OPENFORCE_HOUR) moves the lanterns with the light.
        let lantern_day = sf_render::live_window::day_override().unwrap_or(day);
        effects.extend(sf_render::building_effects::scene_effects(
            &self.world,
            &self.live.building_bones,
            lantern_day,
            &self.falling_drop(),
        ));
        effects.extend(self.monument_flames());
        // The parts of a building landing in place (DESTRUCT-01-BUILDUP): the data's `Build`
        // dust, small, at the part's foot.
        for dust in self.live.buildup.puffs(clock / 10.0) {
            let Some(record) = self.world.rts.records.get(&dust.building) else {
                continue;
            };
            if !self.cloak_shows_building(record.cell) {
                continue;
            }
            effects.push(sf_render::live::SceneEffect {
                effect: "Build",
                frame: dust.frame,
                cell: record.cell,
                power: 0.8,
                window: Some((dust.age, sf_render::buildup::PUFF_SECONDS)),
                key: 0x30_0000 + dust.key,
            });
        }
        (effects, fades)
    }

    /// How far each falling building's drawn body has sunk, by record index (the engine's sink
    /// 0x0089D5D0/0x0089D4B0: `height * (1 - fraction)`, the fraction `2t/60 - 1`). The flame the
    /// building burns with drops with the body it burns on (DOC-11).
    fn falling_drop(&self) -> BTreeMap<u16, f32> {
        let mut out = BTreeMap::new();
        let tick = self.sim_tick();
        for (index, teardown) in self.world.rts.falling.iter() {
            let Some(record) = self.world.rts.records.get(index) else {
                continue;
            };
            let fall = teardown.saturating_sub(sf_game::rts::assault::TEARDOWN_DELAY);
            let elapsed = tick.saturating_sub(fall);
            if elapsed >= sf_game::rts::assault::TEARDOWN_DELAY {
                continue;
            }
            let fraction =
                1.0 - 2.0 * (elapsed.min(sf_game::rts::assault::TEARDOWN_DELAY) as f32 / 60.0);
            let label = format!(
                "building {} at {},{}",
                record.kind, record.cell.x, record.cell.y
            );
            let height = self
                .live
                .scene
                .nodes
                .iter()
                .find(|n| n.label == label)
                .and_then(|node| sf_render::scene::solid_of_node(&self.live.scene, node))
                .map(|solid| solid.height)
                .unwrap_or(0.0);
            out.insert(*index, height * (1.0 - fraction));
        }
        out
    }

    /// The flame of a battered monument (O2-10). The owner's word (2026-11-21): an attacked
    /// monument burns exactly like an attacked building. A held stone's power is its life:
    /// the buildings' own rule (`building_effects::burning_power`, the effect pass 0x0089DA20's
    /// damage percent over `BURN_ABOVE`) decides, with the same `BuildingFire` effect and power.
    /// Ours: the flame stands at the stone's cell (a building's stands at its model's `destroy`
    /// bones, which the special objects' models are not read for).
    ///
    /// **The bar beside this flame is not its wound.** `Monument::power` is also the rune power a
    /// claim writes and a production step spends (`write_slot_power` 0x00755740 keeps the current
    /// when it sits below the new maximum), so a stone that was simply claimed reads "a quarter
    /// down" while nothing ever hit it - the owner's "activating bindstones and monuments now
    /// triggers their burn animation". A **blow** is the only thing that may light this flame: the
    /// blows a stone takes are counted in `Game::monument_damage`, and the flame's damage fraction
    /// is those blows over the slot's maximum, so a claim (which moves the maximum) and the slot's
    /// healing (0x006BE750) both leave it dark (RTS-01-66).
    pub fn monument_flames(&self) -> Vec<sf_render::live::SceneEffect> {
        self.world
            .rts
            .monuments
            .values()
            .filter(|m| m.owner != 0)
            .filter_map(|m| {
                let damage = self.monument_damage.get(&m.object).copied().unwrap_or(0);
                let power = sf_render::building_effects::burning_power(
                    m.power_max.saturating_sub(damage),
                    m.power_max,
                )?;
                Some(sf_render::live::SceneEffect {
                    effect: "BuildingFire",
                    frame: sf_render::live::cell_effect_frame(&self.live.heights, m.cell, 0),
                    cell: m.cell,
                    power,
                    window: None,
                    key: 0x20_0000 + u32::from(m.object),
                })
            })
            .collect()
    }
}

/// The pose an effect's anchor hangs on a figure: the pose the scene **drew** this frame - its
/// yaw and, for a corpse, the rest transform (roll, slide, lift) `pose_updates` laid on the held
/// die clip - and nothing recomputed. `fallback_turn` is the scene's facing for a figure no frame
/// has posed yet, which is the undressed pose the scene draws first.
///
/// The loot shimmer (LOOT-01-10) hangs on the corpse's chest bone, so it must sit on the body as
/// drawn. The base recomputed a rest of its own from `Figure::corpse_pose()`, which derives a
/// rest for **every** dead figure (a retail save's corpse included) while the scene lays one only
/// when ragdolls turned it on - so with the ragdolls off the shimmer was lifted and turned off a
/// body drawn as the plain die frame: the owner's "loot lights are not aligned with the corpses
/// anymore" (FIG-JOB-14 / r44 figanim).
pub(super) fn anchor_pose(
    fallback_turn: f32,
    drawn: Option<DrawnPose>,
) -> (f32, sf_render::RestPose) {
    match drawn {
        Some(pose) => (
            pose.yaw - sf_render::figure_model::MESH_FORWARD_YAW,
            pose.rest,
        ),
        None => (fallback_turn, sf_render::RestPose::default()),
    }
}

impl Game {
    /// The art the figures that come into the world later (script spawns) are dressed from;
    /// without it they are drawn as boxes.
    pub fn attach_art(&mut self, art: Option<Art>, look: sf_render::HeroLook) {
        // The streaming load (PERF-01-RAM) is over: the scene is built. What the game draws from
        // this art from now on (the hero's bust and portraits, the face bake, figures that come
        // in later) reads texels on the CPU or uploads them itself, so it takes real pixels.
        // The window still reads the first scene's files through `source_bytes`.
        if let Some(art) = art.as_ref() {
            art.set_streaming(false);
        }
        self.figure_art = art.map(|a| (a, look));
    }

    /// Whether the model `figure` would be drawn with is already loaded (the scene's, or read
    /// ahead behind the loading screen): a figure that comes into the world then costs no file
    /// read. `true` without art.
    #[cfg_attr(not(test), allow(dead_code))]
    pub fn model_is_ready(&self, figure: &Figure) -> bool {
        self.figure_art
            .as_ref()
            .is_none_or(|(art, look)| self.live.model_is_ready(art, *look, &self.world, figure))
    }

    /// The art this game draws its figures from, for the settings that reach the art itself (the
    /// HD textures switch, ours, ASSETS-02-CURATED).
    pub fn figure_art(&self) -> Option<&Art> {
        self.figure_art.as_ref().map(|(a, _)| a)
    }

    /// Dress the hero for the equipment page's detail view when the page is showing and the worn
    /// items differ from what the last model was made for (the live scene keeps the model it was
    /// built with, so a changed outfit needs its own).
    pub(super) fn sync_inventory_hero(&mut self) {
        self.sync_hero_buttons();
        if !self
            .ui
            .as_ref()
            .is_some_and(crate::ingame::GameUi::wants_inventory_dressing)
        {
            return;
        }
        // A **waiting** hero the pages show (the rune board's place with no summon): its
        // detail picture is its record's dressed figure (`hero_slot_bust`), the cache key is
        // the store's worn set with the place (SCRIPT-02-16).
        let waiting = self
            .ui
            .as_ref()
            .and_then(|ui| ui.waiting_hero_place(&self.world, self.hero));
        if let Some(place) = waiting {
            let owner = self.world.figure(self.hero).map_or(1, |f| f.owner);
            let character = place + 1;
            let worn = self
                .world
                .heroes
                .equipment
                .get(&(owner, character))
                .copied()
                .unwrap_or([0; 16]);
            let mut key: Vec<u16> = worn.to_vec();
            key.push(u16::from(character));
            key.push(u16::MAX);
            let board = self.world.heroes.board(owner).heroes;
            // Only a change re-dresses: the characters' update moves the pictures' epoch, so
            // calling it every frame dropped every picture of the waiting hero and the view kept
            // the previous one, the avatar's (owner row r65).
            for place in 0..5u8 {
                key.push(board.get(usize::from(place)).copied().unwrap_or(0));
                key.push(self.world.summoned_hero(owner, place).unwrap_or(u16::MAX));
            }
            if self.ui.as_ref().and_then(|ui| ui.inventory_hero_key()) == Some(key.as_slice()) {
                return;
            }
            let mut present = [false; sf_ui::charwin::CHARACTER_BUTTONS];
            if let Some(p) = present.first_mut() {
                *p = true;
            }
            let mut unsummoned = [false; 5];
            for slot in 0..5u8 {
                let rune = board.get(usize::from(slot)).copied().unwrap_or(0);
                if rune != 0 || self.world.summoned_hero(owner, slot).is_some() {
                    if let Some(p) = present.get_mut(usize::from(slot) + 1) {
                        *p = true;
                    }
                }
                if rune != 0 {
                    if let Some(u) = unsummoned.get_mut(usize::from(slot)) {
                        *u = true;
                    }
                }
            }
            let board_busts: [Option<sf_ui::Bust>; 5] = std::array::from_fn(|slot| {
                if unsummoned.get(slot).copied().unwrap_or(false) {
                    u8::try_from(slot)
                        .ok()
                        .and_then(|p| self.hero_slot_bust(owner, p))
                } else {
                    None
                }
            });
            let bust = self.hero_slot_bust(owner, place);
            let avatar = self.bust_of(self.hero);
            let Some(ui) = self.ui.as_mut() else {
                return;
            };
            ui.set_inventory_characters(present, usize::from(character), avatar, board_busts);
            ui.set_inventory_hero(key, bust);
            return;
        }
        let Some(ui) = self.ui.as_mut() else {
            return;
        };
        // The character the inventory shows: the avatar, or the selected summoned hero.
        let subject = ui.inventory_subject(&self.world, self.hero);
        let Some(figure) = self.world.figure(subject) else {
            return;
        };
        let mut key = figure.equipment.to_vec();
        key.push(subject);
        key.push(u16::from(
            crate::ingame::figure_bust(
                &self.live,
                self.figure_art.as_ref().map(|(a, _)| a),
                self.hero,
            )
            .is_some(),
        ));
        let owner = figure.owner;
        let mut present = [false; sf_ui::charwin::CHARACTER_BUTTONS];
        if let Some(p) = present.first_mut() {
            *p = true;
        }
        // The character buttons follow the rune board, not the summons: place k's button shows
        // while the place holds a hero rune (`0x009BF5D0` tests the board record of each place,
        // the player's item page 0x11 at `+0x12A84`; UI-01-79).
        let board = self.world.heroes.board(owner).heroes;
        let mut index = 0;
        let mut unsummoned = [false; 5];
        for place in 0..5u8 {
            let rune = board.get(usize::from(place)).copied().unwrap_or(0);
            key.push(rune);
            let summoned = self.world.summoned_hero(owner, place);
            key.push(summoned.unwrap_or(u16::MAX));
            if rune != 0 || summoned.is_some() {
                if let Some(p) = present.get_mut(usize::from(place) + 1) {
                    *p = true;
                }
            }
            if let Some(hero) = summoned {
                if hero == subject {
                    index = usize::from(place) + 1;
                }
            } else if rune != 0 {
                if let Some(u) = unsummoned.get_mut(usize::from(place)) {
                    *u = true;
                }
            }
        }
        let record = self.world.hero_record_of(subject);
        if ui.inventory_hero_key() == Some(key.as_slice()) {
            return;
        }
        // The face of a hero that waits on the board: its record's figure (no live model).
        let board_busts: [Option<sf_ui::Bust>; 5] = std::array::from_fn(|place| {
            if unsummoned.get(place).copied().unwrap_or(false) {
                u8::try_from(place)
                    .ok()
                    .and_then(|p| self.hero_slot_bust(owner, p))
            } else {
                None
            }
        });
        let Some(ui) = self.ui.as_mut() else {
            return;
        };
        let bust = self.figure_art.as_ref().and_then(|(art, look)| {
            // A rune hero wears its figure's own head and sex (its record at creation, r64).
            let look = if record.is_some() {
                hero_look(figure, record)
            } else {
                *look
            };
            let recipe = art.dress_colour(figure, look, self.world.body_colour(figure.owner))?;
            let model = sf_render::FigureModel::load(art, &recipe).ok()?;
            Some(sf_ui::Bust::from_pose(
                &model,
                Some(sf_render::figure_anim::ClipKind::Idle),
                0.0,
                crate::ingame::BUST_YAW,
            ))
        });
        let class = crate::ingame::figure_class(&self.world, self.hero, self.hero);
        let avatar = crate::ingame::figure_bust(
            &self.live,
            self.figure_art.as_ref().map(|(a, _)| a),
            self.hero,
        )
        .map(|b| b.with_class(class));
        ui.set_inventory_characters(present, index, avatar, board_busts);
        ui.set_inventory_hero(key, bust);
    }

    /// Give every live figure that has no node of its own one (a script spawn, a figure that
    /// took over a freed slot): the old node of a taken-over slot is hidden. The new nodes are
    /// drawn once the renderer is rebuilt ([`Game::take_scene_change`]).
    pub(super) fn sync_figures(&mut self) {
        // A scenario's fixed clock builds every new figure in its tick: the wall-clock budget
        // made the tick a figure appeared in depend on the machine (nondet28).
        let budget = if sf_render::frame_tick_budget() > 0 {
            std::time::Duration::MAX
        } else {
            SYNC_FIGURES_BUDGET
        };
        self.sync_figures_within(budget);
    }

    /// [Game::sync_figures] with the tick's budget given (the test's lever).
    pub(super) fn sync_figures_within(&mut self, budget: std::time::Duration) {
        // A figure needs a new node when its mesh is wrong: it is new (no entry), a later figure
        // took the slot (a different unit id), or its **outfit changed** — the hero equipping an
        // item (the owner's round-35 regression: the worn equipment was not visible in-game
        // because the model was only rebuilt for a unit-id change).
        let fresh: Vec<(u16, Figure)> = self
            .world
            .figures()
            .filter(|(i, f)| {
                !f.is_free() && self.drawn_as.get(i) != Some(&(f.unit_id, f.equipment))
            })
            .map(|(i, f)| (i, f.clone()))
            .collect();
        if fresh.is_empty() {
            return;
        }
        // A wave or a script spawn can bring dozens of figures in one tick, each new dressing a
        // model to load and skin: all of them in one tick was a 240-700 ms frame (O2-5, the
        // owner's freezes). A tick builds nodes for as long as its budget lasts (at least one
        // figure); the rest keep no entry in drawn_as and are the next tick's.
        let started = std::time::Instant::now();
        let mut redrawn: Vec<u16> = Vec::new();
        for (slot, figure) in fresh {
            if !redrawn.is_empty() && started.elapsed() > budget {
                break;
            }
            redrawn.push(slot);
            // A figure on its headed drawing goes back to its own first (FACE-02-36).
            self.face_head_release_now(slot);
            // A figure of the same unit keeps its old body, posed and moving, until the scene
            // hand-over: the renderer still holds that node and mesh. A new owner of the slot
            // (another unit, a shape change) hides the old body at once and draws nothing until
            // the hand-over (SLOT-BODY).
            let before = self.drawn_as.get(&slot).copied();
            let has_old = self.live.figures.iter().any(|f| f.index == slot);
            let keeps_old = has_old && before.is_some_and(|(unit, _)| unit == figure.unit_id);
            if !keeps_old {
                if let Some(at) = self.live.figures.iter().position(|f| f.index == slot) {
                    self.live.retire_figure(at);
                }
            }
            // A rune hero wears its figure's own head and sex (r64), not the avatar's.
            let look = |avatar: sf_render::HeroLook| {
                let record = self.world.hero_record_of(slot);
                if record.is_some() {
                    hero_look(&figure, record)
                } else {
                    avatar
                }
            };
            let art = self.figure_art.as_ref().map(|(a, l)| (a, look(*l)));
            // Staged hidden: it joins the live figures at the scene hand-over. The old body kept
            // above is still in `figures`, so its node and mesh are not free for this one.
            self.live
                .push_pending_figure(slot, &figure, Some(self.hero), art, &self.world);
            self.drawn_as
                .insert(slot, (figure.unit_id, figure.equipment));
            self.poses.remove(&slot);
            // A figure in a new outfit is the same figure where it was: it keeps its drawn motion
            // (a fresh one stands on the cell, up to a cell from the walking body - the avatar's
            // 0.1.8 jumps, and any other figure's snap).
            let redressed = keeps_old && self.motions.contains_key(&slot);
            if !redressed {
                self.motions.insert(
                    slot,
                    FigureMotion::at((figure.cell.x, figure.cell.y), figure.direction),
                );
                if slot == self.hero {
                    // A new avatar: the close-up walk's line no longer says where it stands.
                    self.walk_guide = None;
                    self.walk_pull = super::camera::WalkPull::default();
                }
            }
        }
        // The figures were just placed (a scene rebuild, a spawn). Other figures' nodes do not
        // touch the close-up walk: its line used to be dropped here for a villager's new tool,
        // and the avatar jumped off the line for it. Pose every figure on the next frame, so a figure
        // that a cutscene's script spawns is posed before its first drawn frame instead of
        // standing in the bind pose (the owner's round-35 "still T-posing in cutscenes": the
        // one-shot `pose_all` of the cutscene's begin had already been spent).
        self.pose_all = true;
        self.scene_changed = Some(self.sim_tick());
        // A selected figure that got a new model (a worker turned specialist) shows it in the
        // detail view: the bust was cut from the model it had when it was selected.
        self.refresh_selection_busts(&redrawn);
    }

    /// The face of the hero a rune board place holds, for the hero monument's buttons (0x00A4FBB0
    /// shows the hero's own picture on `ui_btn_qs_bg_heroavatar_blue`, not the rune item): the
    /// figure its record makes (`World::hero_figure`, as the summon builds it) dressed with the
    /// record's head and sex and rendered like the dialog's bust. `None` without art or a record.
    pub(super) fn hero_slot_portrait(
        &self,
        player: u16,
        slot: u8,
        size: u32,
    ) -> Option<sf_render::hud::Surface> {
        let item = self
            .world
            .heroes
            .board(player)
            .heroes
            .get(usize::from(slot))
            .copied()
            .filter(|i| *i != 0)?;
        let size = size.max(1);
        // The face follows the character's worn items (the engine re-makes the quick-select gfx
        // from the record on every update, 0x009F28A0): a picture cut before an item was put on
        // showed the hero naked for good (r66, the owner's "not updating on equip change").
        let worn = {
            use std::hash::{Hash, Hasher};
            let mut h = std::collections::hash_map::DefaultHasher::new();
            self.world
                .heroes
                .equipment
                .get(&(player, slot + 1))
                .hash(&mut h);
            self.world
                .heroes
                .records
                .contains_key(&(player, slot))
                .hash(&mut h);
            h.finish()
        };
        let key = (item, size, worn);
        if let Some(pic) = self.hero_slot_portraits.borrow().get(&key).cloned() {
            return Some(pic);
        }
        let bust = self.hero_slot_bust(player, slot)?;
        // The portrait camera centres on 1.495 instead of 1.69 for a female character: the
        // quick-select gfx is re-made from the character record (0x009F28A0), whose sex byte
        // (`+0x1A`) 0x007DED20 keeps for 0x007DF350's centre test (UI-01-120). The bust was
        // framed as a male, so a heroine's head sat a fifth of the picture too low.
        let female = match self.world.heroes.records.get(&(player, slot)) {
            Some(r) => r.female(),
            None => self
                .world
                .heroes
                .catalog
                .as_ref()
                .and_then(|c| c.record_for(item))
                .is_some_and(|r| r.female()),
        };
        let class = sf_ui::bust::FigureClass {
            female,
            ..bust.class()
        };
        let bust = bust.with_class(class);
        // The place shows the hero's quick-select face (0x00A4FBB0 sets the owner's quick-select
        // gfx): the portrait atlas's camera (0x007DF350, UI-01-117), 0.6 model units round the
        // head. (r63-r67 framed it with the detail view's window.)
        let view = bust.framing(1.0, sf_ui::bust::ENGINE_PORTRAIT);
        let pic = bust.render(size, size, view, false).ok()?;
        let mut kept = self.hero_slot_portraits.borrow_mut();
        // An older outfit's picture of the same place and size is not asked for again.
        kept.retain(|k, _| !(k.0 == item && k.1 == size));
        kept.insert(key, pic.clone());
        Some(pic)
    }

    /// The dialog busts of figures with a face head asset (FACE-02-20, full facial animation):
    /// the dialog npc's bust (and the hero's) poses with the head shown, at the speaker's
    /// weights while it speaks (or a scenario forces its shapes) - the bust animator then poses
    /// it at 25 fps and the bust worker draws it off the frame - and at rest otherwise. A figure
    /// without a head keeps its shipped bust.
    pub(super) fn refresh_face_busts(&mut self) {
        let open = self.ui.as_ref().is_some_and(|ui| ui.dialog_open());
        if !open || !self.face.full() {
            // Once after a dialog: the hero's portrait goes back to the shipped head.
            if !self.face.bust_frames.is_empty() {
                self.face.bust_frames.clear();
                if let Some(ui) = self.ui.as_mut() {
                    ui.set_face_busts(None, None);
                }
            }
            return;
        }
        let headed = |slot: u16| {
            self.live
                .figures
                .iter()
                .find(|f| f.index == slot)
                .and_then(|f| f.model)
                .and_then(|m| self.live.models.get(m))
                .is_some_and(|m| m.face_head().is_some())
        };
        let face_of = |slot: u16| -> Option<(Vec<f32>, bool)> {
            if !headed(slot) {
                return None;
            }
            Some(match self.face.bust_weights.get(&slot) {
                Some(w) => (w.clone(), true),
                None => (vec![0.0; sf_face::synth::N_SHAPES], false),
            })
        };
        let npc = self
            .ui
            .as_ref()
            .and_then(|ui| ui.dialog_npc())
            .and_then(face_of);
        let hero = face_of(self.hero);
        let now = std::time::Instant::now();
        self.face
            .bust_frames
            .insert(self.hero, (now, hero.is_some()));
        if let Some(ui) = self.ui.as_mut() {
            ui.set_face_busts(npc, hero);
        }
        // The cost, every 120 frames, for the profile (poses on the frame, pictures on the
        // bust worker).
        let cost = &mut self.face.bust_cost;
        cost.0 += 1;
        if cost.0 >= 120 {
            cost.0 = 0;
            if std::env::var_os("OPENFORCE_PROFILE").is_some() {
                let (poses, pose_ms, pics, pic_ms) = sf_ui::bust::take_face_cost();
                if poses > 0 || pics > 0 {
                    eprintln!(
                        "profile: face busts: {poses} poses, {pose_ms:.2} ms each (frame); \
                         {pics} pictures, {pic_ms:.2} ms each (bust worker)"
                    );
                }
            }
        }
    }
    /// The bust of the hero a rune board place holds, summoned or not: the figure its record
    /// makes (`World::hero_figure`), dressed with the record's head and sex. `None` without art,
    /// a rune or a record.
    pub(super) fn hero_slot_bust(&self, player: u16, slot: u8) -> Option<sf_ui::Bust> {
        let item = self
            .world
            .heroes
            .board(player)
            .heroes
            .get(usize::from(slot))
            .copied()
            .filter(|i| *i != 0)?;
        let (art, _) = self.figure_art.as_ref()?;
        let record = self
            .world
            .heroes
            .records
            .get(&(player, slot))
            .cloned()
            .or_else(|| self.world.heroes.catalog.as_ref()?.record_for(item))?;
        let figure = self.world.hero_figure(player, slot, &record);
        let look = hero_look(&figure, Some(&record));
        let recipe = art.dress_colour(&figure, look, self.world.body_colour(figure.owner))?;
        let model = sf_render::FigureModel::load(art, &recipe).ok()?;
        Some(sf_ui::Bust::from_pose(
            &model,
            Some(sf_render::figure_anim::ClipKind::Idle),
            0.0,
            crate::ingame::BUST_YAW,
        ))
    }

    /// A small portrait of a figure's model, for the monument queue's hero summon: the figure is
    /// the hidden production (`RESERVED_ONLY`), already dressed and in the live scene.
    pub(super) fn production_portrait(
        &self,
        figure: u16,
        size: u32,
    ) -> Option<sf_render::hud::Surface> {
        let size = size.max(1);
        if let Some(pic) = self
            .production_portraits
            .borrow()
            .get(&(figure, size))
            .cloned()
        {
            return Some(pic);
        }
        let bust = crate::ingame::figure_bust(
            &self.live,
            self.figure_art.as_ref().map(|(a, _)| a),
            figure,
        )?;
        let view = bust.framing(1.0, crate::ingame::DETAIL_VIEW);
        let pic = bust.render(size, size, view, false).ok()?;
        self.production_portraits
            .borrow_mut()
            .insert((figure, size), pic.clone());
        Some(pic)
    }

    /// The point the pose reach centres on: the drawn camera's eye in the game plane. The reach
    /// is a radius from the eye, so a cutscene's or a dialog's camera — which looks at another
    /// scene than the game camera — covers the figures it frames, and the jump between the two
    /// cameras cannot show a T-pose.
    fn pose_centre(&self) -> [f32; 2] {
        [self.view.eye.x, self.view.eye.y]
    }

    /// The re-posed meshes of the model figures the camera draws: the clip follows the figure's
    /// job, its time the job countdown (one-shot clips) or the distance walked / the clock
    /// (loops), its facing the drawn heading ([`FigureMotion`]). `all` poses every figure — the
    /// one full pass a cutscene's begin asks for, which loads every animation clip the scene it
    /// cuts to will need before its first frame is drawn.
    pub(super) fn pose_updates(&mut self, alpha: f32, all: bool) -> Vec<MeshUpdate> {
        // The modelled heads of a dialog, a cutscene or a script's request (FACE-02-36): a
        // figure swapped onto its headed drawing is posed on it below.
        self.face_heads_step();
        // A window that knows what it draws asks for the figures' poses late (perf2-r39): they
        // wait in `late_poses` until `Game::late_mesh_updates` hears which nodes are drawn.
        let late = sf_render::late_poses();
        self.late_poses.clear();
        let seconds = self.animation_seconds();
        let target = self.pose_centre();
        let mut jobs: Vec<PoseJob<'_>> = Vec::new();
        // The living figures' drawn points, for the ragdolls' nudge (H9): only read when the
        // setting is on and a body lies about.
        let walkers: Vec<[f32; 2]> = if self.ragdolls {
            self.live
                .figures
                .iter()
                .filter_map(|fig| {
                    let f = self.figure(fig.index)?;
                    (!f.has_flag(sf_game::figure::figure_flags::DEAD)).then(|| {
                        let (x, y, _) = self.drawn_at(fig.index, f);
                        [x, y]
                    })
                })
                .collect()
        } else {
            Vec::new()
        };
        for fig in &self.live.figures {
            let Some(model) = fig.model.and_then(|m| self.live.models.get(m)) else {
                continue;
            };
            let Some(figure) = self.world.figure(fig.index) else {
                continue;
            };
            if !self.drawn(fig.index, figure) {
                continue;
            }
            // The tick and the sim's own state, read before the pose table is borrowed.
            let tick = self.sim_tick();
            // The third-person walk faces the camera's travel line (ours), not the eight-way
            // step direction (CAM-01-14, FIG-JOB-12): the heading the motion pass eased.
            let hero_yaw = if fig.index == self.hero {
                self.walk_pull.facing()
            } else {
                None
            };
            let state = self.poses.entry(fig.index).or_default();
            // A frozen figure holds its pose (`SetFreezeFlagTrue` "freezes the animation",
            // EFFECT-01-13).
            if figure.has_flag(sf_game::figure::figure_flags::FREEZED) && state.uploaded.is_some() {
                continue;
            }
            let motion = self.motions.get(&fig.index);
            let travelled = motion.map_or(0.0, FigureMotion::travelled);
            let mut heading = motion.map_or_else(
                || heading_of_direction(figure.direction.index()),
                FigureMotion::heading,
            );
            if let Some(yaw) = hero_yaw {
                heading = yaw;
            }
            let (x, y) = (
                f32::from(figure.cell.x) * sf_render::std_camera::CELL_SIZE,
                f32::from(figure.cell.y) * sf_render::std_camera::CELL_SIZE,
            );
            if !all && (x - target[0]).hypot(y - target[1]) > POSE_REACH {
                continue;
            }
            // A corpse lies still: after the death clip (job 41) the rot and release jobs keep
            // the last frame of it instead of falling back to the idle loop, which would stand
            // the dead monster up again.
            let lying = figure.has_flag(sf_game::figure::figure_flags::DEAD)
                && figure.job.id != sf_game::JobId::DIE;
            // A corpse whose save carried no pose (a retail save, DOC-13) draws the settled
            // no-killer pose derived from its own record; one that died in this run draws the
            // seeded pose.
            let corpse = figure
                .corpse_pose()
                .filter(|_| figure.has_flag(sf_game::figure::figure_flags::DEAD));
            // With the ragdolls off the corpse is the original's: the die movie's last frame, in
            // the place and heading it died in, turned with the ground (below). The seeded rest pose of FIG-JOB-14 (a turn, a
            // roll, a slide) was ours and is no longer drawn (r44 figanim, FIG-JOB-15).
            let mut kind = if lying {
                ClipKind::Die
            } else {
                // A cast aimed at the caster itself resolves with `resolveself`.
                let at_self = figure.job.target.kind == 1 && figure.job.target.index == fig.index;
                clip_for_cast(figure.job.id.0, figure.job.flags, at_self)
            };
            // A walker that stops (a refused step, a rooted figure, the walk's own wait) is drawn
            // standing (`Stance::of`, 0x007DAB80), so its walk or run movie must stand too: the
            // walk clock runs on the distance walked, which has stopped, and would hold a run
            // pose in mid-stride (the owner's "stands mid-run").
            let rooted = self.world.rooted(fig.index);
            if matches!(kind, ClipKind::Walk | ClipKind::Run | ClipKind::War)
                && sf_render::figure_motion::Stance::of(figure.job.id.0, figure.flags, rooted)
                    == sf_render::figure_motion::Stance::Wait
            {
                kind = ClipKind::Idle;
            }
            // The tick this step of the job began.
            let job_start =
                tick as i64 + i64::from(figure.countdown) - i64::from(figure.anim_length);
            // The movies the figure's library registers by weapon, blow, shot and load
            // (0x007DB5F0, 0x007DBE10; FIG-JOB-T4). A model without a library keeps `kind`.
            let mut standing_with_load = false;
            let mut idle_repicked = false;
            if !lying {
                use sf_render::movie_library as movies;
                let load = movies::load_modifier(figure.good);
                let by_library = match kind {
                    ClipKind::Attack => model.blow_kind(
                        figure.job.action_type == sf_game::figure::DUAL_WIELD_ACTION,
                        movies::stabs(fig.index, job_start as u32),
                        sf_game::handlers::SpecialBlow::of(figure.job.flags),
                    ),
                    ClipKind::Aim => {
                        let ends = tick as i64 + i64::from(figure.countdown);
                        let shot = movies::ShotStyle::of_draw(fig.index, job_start, ends);
                        state.shot = Some(shot);
                        model.shot_kind(true, shot.second)
                    }
                    ClipKind::Shoot => {
                        let shot = movies::ShotStyle::of_release(state.shot, fig.index, job_start);
                        state.shot = Some(shot);
                        model.shot_kind(false, shot.second)
                    }
                    ClipKind::Work(10 | 30) => {
                        model.job_kind(movies::job::STOOP, load.unwrap_or(0))
                    }
                    ClipKind::Idle if figure.job.id.0 == movies::job::MELEE_ABILITY => {
                        model.job_kind(movies::job::MELEE_ABILITY, 0)
                    }
                    // A load is asked for before the talk, the war and the specials: a library
                    // without a movie for it stands in its plain idle.
                    ClipKind::Idle => load
                        .and_then(|load| model.job_kind(movies::job::NOTHING, load))
                        .inspect(|_| standing_with_load = true),
                    _ => None,
                };
                kind = by_library.unwrap_or(kind);
            }
            if standing_with_load {
                state.idle_pick = None;
            } else if kind == ClipKind::Idle && sf_game::job::is_idle_class(figure.job.id.0) {
                // The idle class's movie (0x006E3940: job 1, WarriorNothing 42 and the other
                // stand-and-wait jobs; every one is draw job 1 through 0x007DAB80, FIG-JOB-T4
                // rule 6): the talking, war or special variant. A speaker plays its talk movie,
                // a dialog's listener its talking idle, a fighting figure its war idle, everyone
                // else the special the pick drew. The engine picks when it applies a movie
                // (0x007DBE10), keeps it while the job and flags stand and the movie plays
                // (0x007DC050), and picks anew at the current step once the applied movie has
                // run out its length, so the special drawn changes over time. Owned figures
                // (the avatar, soldiers) in job 42 take this arm too.
                let holds = state.idle_pick.is_some_and(|p| {
                    p.holds(figure.job.id, figure.job.flags, figure.flags, seconds)
                });
                if !holds {
                    state.idle_pick = Some(sf_render::IdlePick {
                        job: figure.job.id,
                        job_flags: figure.job.flags,
                        flags: figure.flags,
                        kind: sf_render::nothing_clip(
                            figure.job.flags,
                            figure.flags,
                            fig.index,
                            tick as u32,
                        ),
                        since: seconds,
                        length: 0.0,
                    });
                    idle_repicked = true;
                }
                kind = state.idle_pick.map_or(kind, |p| p.kind);
                // (the war idle is shared with every other idle figure, below)
            } else {
                // Not the idle class's idle (another clip, or a job outside 0x006E3940): the
                // next entry re-picks (the engine's movie change re-runs the pick).
                state.idle_pick = None;
            }
            // The war idle reaches **every** idle figure, not only the idle class (lights21, the
            // owner's "staves and wands are drawn pointing back"): the draw job of every idle
            // sim job is 1 (`0x007DAB80` returns 1 for a job with no movie of its own, job 42
            // WarriorNothing included), and the movie pick's job-1 branch (0x007DB5F0) reads the
            // job flags' WAR bit (0x40) before the per-figure special: war mode draws `idlewar`
            // (`kDrwAnimWar` of the "nothing" group, `object_figure_init.lua`), the clip whose
            // hand bone is animated (174 keys against the plain idle's 2) and holds a staff
            // upright. The owner's six-race save stands its armed heroes in job 42 with WAR set
            // (0x00b0), so the original draws them upright while ours drew the plain idle.
            if kind == ClipKind::Idle && !standing_with_load && war_idle(figure) {
                kind = ClipKind::IdleWar;
            }
            // The talk movies of a figure the idle class's pick does not reach (round 47,
            // talk-r47 item 2): a speaker in a job outside the idle list otherwise stands in
            // its plain idle while it speaks.
            if !standing_with_load {
                if let Some(talk) = talk_clip_override(kind, figure.flags) {
                    kind = talk;
                }
            }
            // A wounded walker limps (0x007DB5F0 job 2; FIG-JOB-T4 rule 10).
            if matches!(kind, ClipKind::Walk | ClipKind::Run | ClipKind::War) {
                kind = sf_render::low_life_walk(
                    kind,
                    figure.stats.life().percent_left(),
                    figure.has_flag(sf_game::figure::figure_flags::RETREATING),
                );
            }
            // A carrier walks the walk group's carry movie (0x007D9EC0 -> 0x007DB5F0 job 2),
            // after the retreat and low-life checks. A run is never carrying (a good clears
            // RUN_MODE, FIG-JOB-24).
            if kind == ClipKind::Walk {
                if let Some(carry) = sf_render::figure_anim::carry_walk(figure.good) {
                    kind = carry;
                }
            }
            let Some((kind, _)) = model.clip(kind) else {
                continue;
            };
            // A movie the library registers several variants of (talk, critical hit) draws one
            // at random each time it is selected (0x008AEDD0, vis-fig-r50): from the library's
            // own seed stream, never the sim's RNG. A looped one (talk) plays its variant from
            // the selection and draws the next when it has played to its end.
            let count = model.variant_count(kind);
            // The economy movie's play mode is its **library's** (RACE-01-39): the elf's sawmill
            // loops where the human's stretches over the stroke, and the human's and dark elf's
            // smith movie is the looped hold/hammer pair.
            let looped = model.clip_looped(kind);
            let job_start = if kind == ClipKind::Hit {
                *state.hurt_start.get_or_insert(job_start)
            } else {
                state.hurt_start = None;
                job_start
            };
            let (variant, variant_time) = if kind == ClipKind::Die {
                // The engine's libraries have one death; ours may have a second (FIG-JOB-60). The
                // body keeps the one it died, through the corpse's jobs and a save.
                let death = *state.death.get_or_insert_with(|| {
                    sf_render::figure_look::death_of(fig.index, corpse.as_ref(), count)
                });
                (death, None)
            } else if count > 1 {
                let seeds = &mut self.movie_seeds;
                let mut drawn = false;
                let (v, t) = state.movie.step(
                    kind,
                    count,
                    seconds,
                    job_start,
                    looped,
                    |v| model.variant_duration(kind, v),
                    |n| {
                        drawn = true;
                        match kind {
                            // Of the figure and its blow, so a replay shows the same one.
                            ClipKind::Movie(_) => {
                                let began = if looped { tick as i64 } else { job_start };
                                sf_render::movie_library::blow_variant(fig.index, began as u32, n)
                            }
                            _ => seeds.pick(model.animset(), n),
                        }
                    },
                );
                // `OPENFORCE_MOVIE_LOG=1`: every variant drawn (a review aid).
                if drawn && movie_log() {
                    eprintln!(
                        "movie: figure {} {} {kind:?} variant {v} of {count} ({:.2} s) at {seconds:.2} s",
                        fig.index,
                        model.animset(),
                        model.variant_duration(kind, v)
                    );
                }
                (v, looped.then_some(t))
            } else {
                (0, None)
            };
            let duration = model.variant_duration(kind, variant);
            if idle_repicked {
                // The pick's length is the resolved movie's: a special the library does not
                // register resolves to its idle, whose length then runs the pick out.
                if let Some(pick) = state.idle_pick.as_mut() {
                    pick.length = duration;
                }
            }
            // The resolve movie spans jobs 7 and 138 without a restart (0x007DAB80).
            let resolve_seconds = state.cast_chain.step(kind, seconds);
            let clamped = model.clip_clamped(kind);
            let clock = ClipClock {
                countdown: figure.countdown,
                // A movie at its own speed runs from its start, which for the hurt may be an
                // earlier step of the job.
                anim_length: if clamped {
                    (tick as i64 - job_start)
                        .saturating_add(i64::from(figure.countdown))
                        .clamp(0, i64::from(u16::MAX)) as u16
                } else {
                    figure.anim_length
                },
                alpha,
                travelled,
                walked_cells: motion.map_or(0.0, FigureMotion::walked_cells),
                walk_cycle: model.walk_cycle(kind),
                // The engine divides the drawn ground by the model scale (`0x007D9BD0`), so a
                // scaled figure's walk clip plays slower by exactly its scale. The record scale
                // (a script may change it) wins; else the unit's library scale.
                walk_scale: sf_render::live::record_scale(figure.scale).unwrap_or_else(|| {
                    self.figure_art
                        .as_ref()
                        .map_or(1.0, |(a, _)| a.unit_clip_scale(figure.unit_id))
                }) * (1.0 + fig.grow()),
                seconds,
                offset: f32::from(fig.index) * 0.37,
                resolve_seconds,
                work_looped: looped,
                clamped,
            };
            let sim_now = (tick as f64 + f64::from(alpha.clamp(0.0, 1.0)))
                * f64::from(sf_render::figure_motion::TICK_SECONDS);
            let time = if kind == ClipKind::Die {
                // The die movie is registered without a play mode, so it runs clamped at its own
                // speed from the moment job 41 begins (`kGdJobDie`, `object_figure_init.lua`;
                // the movie is not restarted by the corpse jobs, 0x007DAB80), not stretched over
                // the job's two seconds. A corpse never seen dying holds the last frame.
                if state.death_start.is_none() && !lying {
                    let in_job = (f64::from(figure.anim_length.saturating_sub(figure.countdown))
                        + f64::from(alpha.clamp(0.0, 1.0)))
                        * f64::from(sf_render::figure_motion::TICK_SECONDS);
                    state.death_start = Some(sim_now - in_job);
                }
                state.death_start.map_or(duration, |start| {
                    ((sim_now - start) as f32).clamp(0.0, duration)
                })
            } else if lying {
                duration
            } else if let Some(t) = variant_time {
                t.clamp(0.0, duration)
            } else {
                clip_time(kind, duration, &clock)
            };
            if kind != ClipKind::Die {
                state.death_start = None;
                state.death = None;
                state.fall = None;
            }
            let grow = fig.grow();
            let mut rest = sf_render::RestPose::default();
            // The rest and the size as one number for the upload key.
            let mut rest_key = if grow == 0.0 { 0 } else { 1 << 28 };
            if let Some(corpse) = corpse.filter(|_| self.ragdolls && kind == ClipKind::Die) {
                // Ragdolls (H9, ours): the blow carries the falling body; render only. The clock is
                // the movie's own, so the body goes with its fall, and a corpse never seen dying
                // lies where it came to rest.
                let fall = match state.fall {
                    Some((v, fall)) if v == variant => fall,
                    _ => {
                        let fall = model.clip_variant(kind, variant).map_or(
                            sf_render::figure_motion::FallWindow {
                                start: 0.0,
                                end: 0.0,
                            },
                            |(_, movie)| sf_render::figure_motion::FallWindow::of(movie),
                        );
                        state.fall = Some((variant, fall));
                        fall
                    }
                };
                let since = state
                    .death_start
                    .map_or(f32::MAX, |start| (sim_now - start) as f32);
                let heights = &self.live.heights;
                // The ragdoll is laid on the point the base transform draws (motion.position);
                // after Die's end the sim's corpse cell can be one step away and Stance::Dead
                // glides the drawn base there at 1.5 cells/s, so using the raw cell here sampled
                // the ground at the destination and made a thrown body jump.
                let (bx, by) = motion.map_or((x, y), |m| {
                    let p = m.position();
                    (
                        p[0] * sf_render::std_camera::CELL_SIZE,
                        p[1] * sf_render::std_camera::CELL_SIZE,
                    )
                });
                let ground = heights.world_height(bx, by);
                let (yaw, pose) = sf_render::figure_motion::ragdoll_rest(
                    &corpse,
                    heading,
                    since,
                    fall,
                    state.nudge,
                    |[dx, dy]| heights.world_height(bx + dx, by + dy) - ground,
                );
                heading = yaw;
                rest = pose;
                rest_key += if since >= fall.at_rest() {
                    // Settled: walkers may nudge it a little; the body is not moved otherwise.
                    let body = [bx + rest.slide[0], by + rest.slide[1]];
                    for w in &walkers {
                        state.nudge = sf_render::figure_motion::nudge_from(state.nudge, body, *w);
                    }
                    settled_key(&rest)
                } else {
                    (since * 60.0) as i32 + 1
                };
            } else if kind == ClipKind::Die {
                // Without the ragdolls the body is the original's: the movie as it is, turned with
                // the ground under its hip from the moment it dies (0x008AAF50, FIG-JOB-62). A
                // ragdoll follows the ground by itself, above.
                let heights = &self.live.heights;
                let (x, y, ground) = motion.map_or((x, y, heights.world_height(x, y)), |m| {
                    sf_render::drawn_position(heights, m.position())
                });
                let hip = model
                    .bone_points_variant(
                        Some((kind, variant)),
                        time,
                        &[sf_render::BoneLookup::Name("Pelvis")],
                    )
                    .first()
                    .copied()
                    .flatten()
                    .map_or([0.0; 2], |[hx, hy, _]| {
                        let turn = heading - sf_render::figure_model::MESH_FORWARD_YAW;
                        let (sin, cos) = turn.sin_cos();
                        let size = 1.0 + grow;
                        [(hx * cos - hy * sin) * size, (hx * sin + hy * cos) * size]
                    });
                rest = sf_render::figure_motion::slope_rest(hip, heading, |[dx, dy]| {
                    heights.world_height(x + dx, y + dy) - ground
                });
                if rest != sf_render::RestPose::default() {
                    rest_key += settled_key(&rest);
                }
            }
            rest.grow = grow;
            // Every figure the frame draws is posed at [`POSE_FPS`] (perf-r47): the engine poses
            // every drawn figure every frame (`UpdateAnims` 0x007DBE10). A distance floor keyed
            // on the camera's own eye made a cutscene's wide shot - every figure far from the
            // eye - animate at 15 fps, which the owner saw as stepping.
            let fps = pose_fps();
            let frame = (time * fps) as u32;
            let time = frame as f32 / fps;
            state.clip = Some((kind, time));
            // The frame time of the ease and the fade; a figure not posed for a while (far from
            // the camera, or the first sight) starts from its facing and clip.
            let dt = match state.last_seconds {
                Some(last) if seconds - last <= 0.5 => (seconds - last).max(0.0),
                _ => {
                    state.yaw = None;
                    state.fade = sf_render::Crossfade::default();
                    0.0
                }
            };
            state.last_seconds = Some(seconds);
            // The engine's turn (0x007DA8A0) is the drawing's, not an extra ease.
            let yaw = heading;
            state.yaw = Some(yaw);
            let outgoing = state
                .fade
                .step_variant(kind, variant, time, dt, looped, |k, v| {
                    model.variant_duration(k, v)
                });
            let weight = outgoing.map_or(u8::MAX, |(_, _, _, w)| (w * 64.0) as u8);
            let carry = (figure.good != 0).then_some(figure.good);
            let key = (
                (kind, variant),
                frame,
                (yaw * 200.0) as i32,
                weight,
                carry,
                rest_key,
            );
            state.drawn = Some(DrawnPose {
                to: (kind, variant, time),
                outgoing,
                yaw,
                carry,
                rest,
            });
            let cloth_generation = sf_render::cloth::generation();
            if state.cloth_generation != cloth_generation {
                state.cloth_generation = cloth_generation;
                state.uploaded = None;
            }
            if state.uploaded == Some(key) {
                continue;
            }
            // A frozen figure holds the pose it had when it froze: it is posed now, drawn or not.
            let frozen = figure.has_flag(sf_game::figure::figure_flags::FREEZED);
            if let (true, false, Some(model_index)) = (late, frozen, fig.model) {
                self.late_poses.push(LatePose {
                    node: fig.node,
                    slot: fig.index,
                    model: model_index,
                    mesh: fig.mesh,
                    to: (kind, variant, time),
                    outgoing,
                    yaw,
                    carry,
                    rest,
                    key,
                });
                continue;
            }
            state.uploaded = Some(key);
            jobs.push(PoseJob {
                model,
                mesh: fig.mesh,
                to: (kind, variant, time),
                outgoing,
                yaw,
                carry,
                rest,
            });
        }
        let mut out = pose_all_jobs(&jobs);
        // The monument banners wave (RENDER-01-26): a claimed monument's own animation.
        out.extend(self.live.banner_updates(seconds));
        // The selected monument's rally flag waves (RTS-01-43).
        out.extend(self.live.rally_flag_updates(seconds));
        // The buildings' flags and pennants wave (RENDER-01-37).
        out.extend(self.live.building_flag_updates(seconds));
        // The farm animals idle in their pens (RENDER-01-37 item 3).
        out.extend(self.live.building_animal_updates(seconds));
        // The cut birds beat their wings (BIRDS-01, restored content).
        out.extend(self.live.bird_updates(seconds));
        // The debris of fallen buildings (DESTRUCT-01, render-only): the solver steps on the
        // sim clock, the posed pieces ride the frame's mesh updates.
        out.extend(self.live.collapse.updates(
            &mut self.live.scene,
            &self.live.heights,
            &mut self.live.base_transforms,
            self.world.tick,
            alpha,
        ));
        // The parts of buildings under construction (DESTRUCT-01-BUILDUP), on the sim clock too.
        out.extend(self.live.buildup.updates(
            &mut self.live.scene,
            sf_render::buildup::sim_seconds(self.world.tick, alpha),
        ));
        // The map objects whose mesh ships its own clip (RENDER-01-31): a gate, a stone wall, a
        // crane, a flag plays it once from the moment it appears.
        out.extend(self.live.object_anim_updates(seconds));
        // A chest whose lid is opening plays its `_open` clip once (SCRIPT-02-13).
        out.extend(self.live.object_state_updates(seconds));
        out
    }

    /// `OPENFORCE_ANIM_PROBE`: this frame's animation clocks (see `anim_probe`).
    pub(super) fn anim_probe_frame(&self, alpha: f32) {
        if !crate::anim_probe::on() {
            return;
        }
        let target = self.pose_centre();
        let mut near: Vec<(f32, u16)> = self
            .live
            .figures
            .iter()
            .filter_map(|fig| {
                let f = self.world.figure(fig.index)?;
                let (x, y) = (
                    f32::from(f.cell.x) * sf_render::std_camera::CELL_SIZE,
                    f32::from(f.cell.y) * sf_render::std_camera::CELL_SIZE,
                );
                self.poses.get(&fig.index)?.uploaded?;
                Some(((x - target[0]).hypot(y - target[1]), fig.index))
            })
            .collect();
        near.sort_by(|a, b| a.0.total_cmp(&b.0));
        let seconds = self.animation_seconds();
        let mut line = format!("{},{alpha:.4},{seconds:.4}", self.sim_tick());
        for (_, index) in near.iter().take(6) {
            let (px, py) = self
                .motions
                .get(index)
                .map_or((0.0, 0.0), |m| (m.position()[0], m.position()[1]));
            let state = self.poses.get(index);
            let frame = state.and_then(|s| s.uploaded).map_or(0, |k| k.1);
            let clip = state
                .and_then(|s| s.clip)
                .map_or(String::new(), |(k, t)| format!("{k:?}@{t:.3}"));
            line.push_str(&format!(",f{index}:{px:.4}:{py:.4}:pose{frame}:{clip}"));
        }
        crate::anim_probe::frame(&line);
    }

    /// The held-back poses of the figures whose node is drawn this frame (`drawn[node]`),
    /// posed as [`Game::pose_updates`] would have; the others keep their last upload and are
    /// posed once a frame draws them.
    pub(super) fn late_pose_updates(&mut self, drawn: &[bool]) -> Vec<MeshUpdate> {
        let started = std::time::Instant::now();
        let pending = std::mem::take(&mut self.late_poses);
        let mut jobs: Vec<PoseJob<'_>> = Vec::with_capacity(pending.len());
        for pose in &pending {
            if !drawn.get(pose.node).copied().unwrap_or(false) {
                continue;
            }
            let Some(model) = self.live.models.get(pose.model) else {
                continue;
            };
            if let Some(state) = self.poses.get_mut(&pose.slot) {
                state.uploaded = Some(pose.key);
            }
            jobs.push(PoseJob {
                model,
                mesh: pose.mesh,
                to: pose.to,
                outgoing: pose.outgoing,
                yaw: pose.yaw,
                carry: pose.carry,
                rest: pose.rest,
            });
        }
        let posed = pose_all_jobs(&jobs);
        if let Some(probe) = self.longrun.as_mut() {
            probe.late(
                started.elapsed().as_secs_f64() * 1000.0,
                posed.len(),
                pending.len(),
            );
        }
        posed
    }
}

#[cfg(test)]
mod tests {
    use super::settled_key;
    use sf_render::RestPose;

    /// The ground under a settled body is moved for a building: the body is posed again.
    #[test]
    fn a_settled_body_is_posed_again_when_its_ground_moves() {
        let lies = RestPose {
            slide: [0.4, -0.2],
            lift: 0.1,
            slope: [0.05, 0.0],
            ..RestPose::default()
        };
        let key = settled_key(&lies);
        assert_eq!(key, settled_key(&lies));
        let (mut raised, mut leant, mut pushed) = (lies, lies, lies);
        raised.lift += 0.02;
        leant.slope[1] += 0.02;
        pushed.slide[0] += 0.02;
        for moved in [raised, leant, pushed] {
            assert_ne!(key, settled_key(&moved));
        }
        // Clear of a falling body's numbers and of the size's bit.
        assert!(key >= 1 << 29 && key & (1 << 28) == 0);
    }
}
