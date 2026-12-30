// SPDX-License-Identifier: GPL-3.0-or-later
//! The background warm-up of the player's building plans (placestutter20, PERF-01-PLACE; ours, a
//! performance measure: it only moves **when** a drawable is built).
//!
//! Once the map is shown, a worker thread builds each plan's drawables in a scene of its own
//! ([`sf_render::objects::prepare_building`]); the game's thread merges one finished kind every
//! [`PACE_TICKS`] ticks, and the next scene hand-over uploads it. Nothing of it is on the load's
//! path. A plan clicked before its turn is built by the click, once.
//!
//! On a scenario's fixed clock the game's thread waits for the worker, so a kind lands on the
//! same tick in every run; in play it never waits.

use std::collections::BTreeSet;
use std::sync::mpsc::{sync_channel, Receiver, TryRecvError};
use std::time::Instant;

use sf_render::buildup::plan::BuildPlan;
use sf_render::buildup::CutJob;
use sf_render::objects::{prepare_building, ObjectLibrary, PreparedBuilding};

use super::Game;

/// Ticks between two merges: each merged kind is a hand-over of its own to the renderer, so
/// they do not pile into one upload.
const PACE_TICKS: u64 = 2;
/// How often the player's boards are looked at for plans not yet asked for (a claimed
/// monument, a learned scroll, a first worker of another race).
const LOOK_TICKS: u64 = 10;

/// Threads that cut the kinds of a loaded map's sites.
const CUTTERS: usize = 4;

/// What the worker sends.
enum Warmed {
    /// The object and building libraries, when the game had not read them yet.
    Library(Box<ObjectLibrary>),
    /// A kind's drawables and, with the parts look on (DESTRUCT-01-BUILDUP), its cut.
    Building(Box<PreparedBuilding>, Option<Box<BuildPlan>>),
}

/// The warm-up's state.
#[derive(Default)]
pub(crate) struct PlanWarm {
    /// The running worker's results.
    results: Option<Receiver<Warmed>>,
    /// The kinds handed to a worker so far.
    asked: BTreeSet<u8>,
    /// The tick of the next merge, or of the next look at the boards.
    next: u64,
    /// When the running worker started, its tick, and the kinds merged since.
    run: Option<(Instant, u64, usize)>,
    /// The longest merge of the run, ms.
    worst_merge: f64,
    /// The cuts asked for by sites, while they run: kind, body mesh, plan.
    cuts: Vec<Receiver<(u8, usize, Option<BuildPlan>)>>,
}

/// The order the plans are prepared in: board by board as given (the likeliest first), inside a
/// board the lower tier first, then the cheaper plan, then the board's own order. A kind is
/// listed once.
fn warm_order(boards: &[Vec<u8>], rank: impl Fn(u8) -> (u8, u32)) -> Vec<u8> {
    let mut seen = BTreeSet::new();
    let mut out = Vec::new();
    for board in boards {
        let mut board = board.clone();
        board.sort_by_key(|kind| rank(*kind));
        out.extend(board.into_iter().filter(|kind| seen.insert(*kind)));
    }
    out
}

impl Game {
    /// The plans not yet handed to a worker, likeliest first: what an open plan UI shows (the
    /// selected workers' races, the global menu's race), then the hero's race, then every race
    /// the player has a worker of.
    fn unwarmed_plans(&self) -> Vec<u8> {
        let Some(catalog) = self.world.rts.catalog.as_ref() else {
            return Vec::new();
        };
        let player = self.player();
        let mut races: Vec<u8> = self
            .selected_workers()
            .into_iter()
            .filter_map(|slot| self.figure(slot).map(|f| f.race))
            .collect();
        if self.rts.build_menu_open {
            races.push(self.rts.build_menu_race);
        }
        races.push(self.figure(self.hero).map_or(0, |f| f.race));
        races.extend(self.build_menu_races());
        let boards: Vec<Vec<u8>> = races
            .into_iter()
            .map(|race| self.world.building_plans(player, race))
            .collect();
        let requires = catalog
            .buildings
            .iter()
            .map(|(kind, def)| (*kind, def.requires))
            .collect();
        let order = warm_order(&boards, |kind| {
            let cost = catalog
                .buildings
                .get(&kind)
                .map_or(0, |def| def.cost.iter().map(|(_, n)| u32::from(*n)).sum());
            (sf_ui::buildmenu::tier_of(kind, &requires), cost)
        });
        let c = &self.rts.construction;
        let known = |k: &u8| c.warm.asked.contains(k) || self.rts.preview.nodes.contains_key(k);
        order.into_iter().filter(|k| !known(k)).collect()
    }

    /// Cut the kinds of the sites nobody prepared (another player's, a save's half built ones,
    /// DESTRUCT-01-BUILDUP). In play a worker does it, some tenths of a second in which the site
    /// rises as in the original; behind the loading screen (`now`) and on a scenario's fixed clock
    /// the caller waits.
    pub(super) fn cut_wanted_parts(&mut self, now: bool) {
        let now = now || sf_render::frame_tick_budget() > 0;
        let wanted = self.live.buildup.take_wanted();
        if !wanted.is_empty() {
            let c = &self.rts.construction;
            let jobs: Vec<CutJob> = wanted
                .into_iter()
                .map(|j| {
                    let model = c.cache.known_anim_model(j.kind());
                    j.with_model(model)
                })
                .collect();
            let (send, results) = std::sync::mpsc::channel();
            let mut shares: [Vec<CutJob>; CUTTERS] = Default::default();
            for (i, job) in jobs.into_iter().enumerate() {
                if let Some(share) = shares.get_mut(i % CUTTERS) {
                    share.push(job);
                }
            }
            for share in shares.into_iter().filter(|s| !s.is_empty()) {
                let send = send.clone();
                let art = self.figure_art().map(|art| art.detached());
                let work = move || {
                    for job in share {
                        let cut = job.run(art.as_ref());
                        // Nobody listens any more: another map.
                        if send.send((job.kind(), job.body(), cut)).is_err() {
                            return;
                        }
                    }
                };
                // Without a thread the kinds rise as in the original.
                let _ = std::thread::Builder::new()
                    .name("parts-cut".into())
                    .spawn(work);
            }
            self.rts.construction.warm.cuts.push(results);
        }
        let clock = sf_render::buildup::sim_seconds(self.world.tick, 0.0);
        let mut waiting = Vec::new();
        for results in std::mem::take(&mut self.rts.construction.warm.cuts) {
            loop {
                let got = if now {
                    results.recv().map_err(|_| TryRecvError::Disconnected)
                } else {
                    results.try_recv()
                };
                match got {
                    Ok((kind, body, cut)) => {
                        let live = &mut self.live;
                        if live.buildup.adopt(
                            &mut live.scene,
                            &mut live.base_transforms,
                            kind,
                            cut,
                            Some(body),
                            clock,
                        ) {
                            self.scene_changed = Some(self.sim_tick());
                        }
                    }
                    Err(TryRecvError::Empty) => {
                        waiting.push(results);
                        break;
                    }
                    Err(TryRecvError::Disconnected) => break,
                }
            }
        }
        self.rts.construction.warm.cuts = waiting;
    }

    /// Start a worker for `kinds`.
    fn start_plan_warm(&mut self, kinds: Vec<u8>) {
        let Some((art, _)) = self.figure_art.as_ref() else {
            return;
        };
        let art = art.detached();
        let library = self.rts.construction.library.clone();
        let warm = &mut self.rts.construction.warm;
        warm.asked.extend(kinds.iter().copied());
        // One result waits at most: the worker is never far ahead of the merges.
        let (send, results) = sync_channel(1);
        let spawned = std::thread::Builder::new()
            .name("plan-warm".into())
            .spawn(move || {
                let library = match library {
                    Some(library) => library,
                    None => {
                        let library = ObjectLibrary::load(&art);
                        if send
                            .send(Warmed::Library(Box::new(library.clone())))
                            .is_err()
                        {
                            return;
                        }
                        library
                    }
                };
                for kind in kinds {
                    let prepared = prepare_building(&art, &library, kind);
                    // The game is gone (another map): stop.
                    let cut = sf_render::buildup::parts()
                        .then(|| sf_render::buildup::plan_of(&prepared, &art).map(Box::new))
                        .flatten();
                    let warmed = Warmed::Building(Box::new(prepared), cut);
                    if send.send(warmed).is_err() {
                        return;
                    }
                }
            });
        // Without a thread every plan is built by its click.
        if spawned.is_ok() {
            warm.results = Some(results);
            warm.run = Some((Instant::now(), self.world.tick, 0));
            warm.worst_merge = 0.0;
        }
    }

    /// Each tick: look for plans to prepare, or merge the next prepared one.
    pub(super) fn pump_plan_warm(&mut self) {
        if self.figure_art.is_none() {
            return;
        }
        let tick = self.world.tick;
        if tick < self.rts.construction.warm.next {
            return;
        }
        let Some(results) = self.rts.construction.warm.results.as_ref() else {
            self.rts.construction.warm.next = tick + LOOK_TICKS;
            let kinds = self.unwarmed_plans();
            if !kinds.is_empty() || self.rts.construction.library.is_none() {
                self.start_plan_warm(kinds);
                // Its first result is taken from the next tick on.
                self.rts.construction.warm.next = tick + 1;
            }
            return;
        };
        let message = if sf_render::frame_tick_budget() > 0 {
            results.recv().map_err(|_| TryRecvError::Disconnected)
        } else {
            results.try_recv()
        };
        match message {
            Ok(Warmed::Library(library)) => {
                self.rts.construction.library.get_or_insert(*library);
            }
            Ok(Warmed::Building(prepared, cut)) => {
                self.merge_prepared_plan(*prepared, cut.map(|c| *c));
                self.rts.construction.warm.next = tick + PACE_TICKS;
            }
            Err(TryRecvError::Empty) => {}
            Err(TryRecvError::Disconnected) => {
                let warm = &mut self.rts.construction.warm;
                warm.results = None;
                if let Some((began, from, merged)) = warm.run.take() {
                    if crate::perf_probe::profiling() {
                        eprintln!(
                            "profile: plan warm-up done: {merged} kind(s) in {:.1} s ({} ticks), longest merge {:.2} ms",
                            began.elapsed().as_secs_f64(),
                            tick - from,
                            warm.worst_merge
                        );
                    }
                }
            }
        }
    }

    /// Take one prepared kind into the scene: its drawables, its preview mesh unless a click
    /// made the preview meanwhile, and the ask for its portrait.
    fn merge_prepared_plan(&mut self, prepared: PreparedBuilding, cut: Option<BuildPlan>) {
        let began = Instant::now();
        let kind = prepared.kind();
        let preview = !self.rts.preview.nodes.contains_key(&kind);
        let meshes = self.live.scene.meshes.len();
        let c = &mut self.rts.construction;
        if let Some(mesh) = c.cache.adopt(&mut self.live.scene, prepared, preview) {
            c.previews.insert(kind, mesh);
        }
        let body = c.cache.body_mesh(kind);
        let clock = sf_render::buildup::sim_seconds(self.world.tick, 0.0);
        if cut.is_some() {
            self.live.buildup.adopt(
                &mut self.live.scene,
                &mut self.live.base_transforms,
                kind,
                cut,
                body,
                clock,
            );
        }
        // The renderer takes the new meshes with its next hand-over. A hand-over already
        // waiting keeps its tick, so the merges cannot hold it back.
        if self.live.scene.meshes.len() > meshes && self.scene_changed.is_none() {
            self.scene_changed = Some(self.sim_tick());
        }
        self.ask_building_portrait(kind);
        let ms = began.elapsed().as_secs_f64() * 1000.0;
        let warm = &mut self.rts.construction.warm;
        warm.worst_merge = warm.worst_merge.max(ms);
        if let Some(run) = warm.run.as_mut() {
            run.2 += 1;
        }
        if crate::perf_probe::profiling() {
            eprintln!(
                "profile: plan kind {kind} merged in {ms:.2} ms (tick {})",
                self.sim_tick()
            );
        }
    }
}

#[cfg(test)]
mod tests {
    use super::warm_order;

    /// The likeliest board comes first; inside a board the lower tier, then the cheaper plan,
    /// then the board's order; a kind two boards hold is prepared once.
    #[test]
    fn plans_are_prepared_board_by_board_lowest_tier_and_cheapest_first() {
        // (tier, cost) by kind.
        let rank = |kind: u8| match kind {
            1 => (2, 10),
            2 => (1, 80),
            3 => (1, 40),
            4 => (1, 40),
            5 => (1, 5),
            _ => (3, 1),
        };
        let boards = vec![vec![1, 2, 4, 3], vec![9, 5, 3]];
        assert_eq!(warm_order(&boards, rank), vec![4, 3, 2, 1, 5, 9]);
    }
}
