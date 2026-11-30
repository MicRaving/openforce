// SPDX-License-Identifier: GPL-3.0-or-later
//! The sites a busy builder walks to next (RTS-01-37, ours).
//!
//! The original's build command sends exactly the workers in the player's selection to the new
//! site (0x006FBE11 -> 0x006FD4C7 for each, no cap and no waiting list). The owner's rule for the
//! global build menu is ours: a site takes as many workers as the building allows; when too few
//! are free, workers still building an earlier site get the new one queued and walk on to it when
//! their current site is done.

use std::collections::VecDeque;

use crate::figure::Cell;
use crate::rts::construction::PlaceError;
use crate::rts::workers::jobs;
use crate::world::World;

/// How many sites one builder holds behind its current one.
pub const MAX_BACKLOG: usize = 3;

impl World {
    /// Workers of `player` that are building an unfinished site now and can take `site` as their
    /// next one: same sector first, then the shortest backlog, then the nearest to `site`.
    pub fn busy_builders(&self, player: u16, site: Cell, count: usize, skip: &[u16]) -> Vec<u16> {
        let sector = self.grid.sector(site);
        let mut found: Vec<(u8, usize, u32, u16)> = self
            .figures()
            .filter(|(i, f)| {
                f.owner == player
                    && f.building != 0
                    && (f.job.id == jobs::BUILDER_WALK || f.job.id == jobs::BUILDER_BUILD)
                    && !skip.contains(i)
                    && self.grid.sector(f.cell) == sector
                    && self
                        .rts
                        .records
                        .get(&f.building)
                        .is_some_and(|r| !r.is_complete())
                    && self.rts.build_backlog.get(i).map_or(0, VecDeque::len) < MAX_BACKLOG
            })
            .map(|(i, f)| {
                (
                    0,
                    self.rts.build_backlog.get(&i).map_or(0, VecDeque::len),
                    crate::buildings::engine_distance(site, f.cell) as u32,
                    i,
                )
            })
            .collect();
        found.sort_unstable();
        found.truncate(count);
        found.into_iter().map(|(_, _, _, i)| i).collect()
    }

    /// Append `building` to the sites each of `workers` walks to after its current one.
    pub fn queue_builders(&mut self, workers: &[u16], building: u16) {
        for &w in workers {
            let list = self.rts.build_backlog.entry(w).or_default();
            if list.len() < MAX_BACKLOG && !list.contains(&building) {
                list.push_back(building);
            }
        }
    }

    /// `0xFB3` with the owner's crew rule: `ready` walk to the site now, `later` (see
    /// [`World::busy_builders`]) get it queued. With nobody ready, one queued builder must stand
    /// in the site's sector.
    pub fn place_building_with_backlog(
        &mut self,
        player: u16,
        kind: u8,
        cell: Cell,
        angle: u16,
        ready: &[u16],
        later: &[u16],
    ) -> Result<u16, PlaceError> {
        if ready.is_empty() {
            let sector = self.grid.sector(cell);
            let near = later.iter().any(|&w| {
                self.figure(w)
                    .is_some_and(|f| self.grid.sector(f.cell) == sector)
            });
            if !near {
                return Err(PlaceError::NoBuilder);
            }
        }
        let index = self.place_building(player, kind, cell, angle, ready)?;
        self.queue_builders(later, index);
        Ok(index)
    }

    /// The construction top-up (ours, RTS-01-37): every unfinished site takes its owner's idle
    /// workers, sites in index order, the nearest first - **up to the site's worker places**.
    ///
    /// The original's build command sends only the player's selection and an idle worker never
    /// seeks a site (job 1 Nothing, 0x006EC620, only resets its countdown), so a site placed while
    /// few workers were free stayed at that crew. The owner asked for the fill, and for it to be
    /// **continuous** - but only up to the builders a site can take: its entry cells (O5-21,
    /// rtsfix13-final: the builder's walk 0x006E4240 claims a free entry cell through 0x006D9EC0
    /// and gives up without one; `World::site_crew`, `site_room`). The `MaxWorkers` byte
    /// (`+0x32`, 0x006C6A80) counts a finished building's workers, not a site's builders.
    ///
    /// A site placed from a worker's own plan row is not topped up
    /// ([`World::keep_site_to_selection`]): there the original's rule runs - the selection builds
    /// and an idle worker never seeks a site.
    pub(crate) fn construction_top_up(&mut self) {
        // A finished or removed site is no longer anybody's selection site.
        if !self.rts.selection_sites.is_empty() {
            let records = &self.rts.records;
            self.rts
                .selection_sites
                .retain(|i| records.get(i).is_some_and(|r| !r.is_complete()));
        }
        if self.rts.top_up_hold {
            return;
        }
        // The incomplete sites in index order with their owner, cell and worker places.
        let sites: Vec<(u16, u16, Cell, u8)> = self
            .rts
            .records
            .iter()
            .filter(|(i, r)| !r.is_complete() && !self.rts.selection_sites.contains(i))
            .map(|(i, r)| (*i, r.owner, r.cell, r.kind))
            .collect();
        for (site, owner, cell, kind) in sites {
            let max_workers = self.site_crew(site, kind);
            let room = crate::rts::construction::site_room(self.site_builders(site), max_workers);
            if room == 0 {
                continue;
            }
            let idle = self.nearest_idle_workers(owner, cell, room);
            if idle.is_empty() {
                continue;
            }
            self.send_builders(&idle, site);
        }
    }

    /// The site `building` was placed from a worker's own plan row (RTS-01-103): only the
    /// selection the command sent builds it, so the top-up and the hand-over skip it. A player
    /// can still order more workers onto it ([`World::order_build`]).
    pub fn keep_site_to_selection(&mut self, building: u16) {
        self.rts.selection_sites.insert(building);
    }

    /// Whether another unfinished site of `player` (not `except`) still has a free builder place:
    /// where a surplus builder can go (the hand-over, O5-20; ours). A worker-row site takes none.
    pub fn has_open_site(&self, player: u16, except: Option<u16>) -> bool {
        self.rts
            .records
            .iter()
            .filter(|(i, r)| {
                r.owner == player
                    && !r.is_complete()
                    && Some(**i) != except
                    && !self.rts.selection_sites.contains(i)
            })
            .any(|(i, r)| {
                crate::rts::construction::site_room(
                    self.site_builders(*i),
                    self.site_crew(*i, r.kind),
                ) > 0
            })
    }

    /// A builder whose site is done takes the next site of its backlog that still needs work.
    /// Returns `true` when it walks on.
    pub(crate) fn next_backlog_site(&mut self, worker: u16) -> bool {
        while let Some(site) = self
            .rts
            .build_backlog
            .get_mut(&worker)
            .and_then(VecDeque::pop_front)
        {
            let open = self
                .rts
                .records
                .get(&site)
                .is_some_and(|r| !r.is_complete() || r.health < r.life_current_max);
            if open {
                self.send_builders(&[worker], site);
                return self
                    .figure(worker)
                    .is_some_and(|f| f.job.id == jobs::BUILDER_WALK);
            }
        }
        self.rts.build_backlog.remove(&worker);
        false
    }

    /// The sites waiting behind a builder's current one, in order (for the order overlay).
    pub fn backlog_of(&self, worker: u16) -> Vec<u16> {
        self.rts
            .build_backlog
            .get(&worker)
            .map(|l| l.iter().copied().collect())
            .unwrap_or_default()
    }
}
