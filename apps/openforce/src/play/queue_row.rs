// SPDX-License-Identifier: GPL-3.0-or-later
//! The global build queue as the player sees and keeps it (owner request 2026-11-26; the original
//! has no plan queue, the queue and its menu are ours): the queue row of the build menu, a click
//! on one of its places, and what a save and a map change keep of the queue.
//!
//! A place of the row is a plan that waits (a ghost on the map, [`super::plan_ghosts`]) or a site
//! the queue started and the player's builders still build, in queue order: the started sites
//! first (they left the queue's front), then the waiting plans. Nothing here is in the
//! simulation: the queue is the window's own state (a peer never sees it, it is not hashed), and a
//! site is an ordinary building whose cancel is the ordinary destroy command with its refund.

use sf_game::Cell;
use sf_ui::buildmenu::QueueItem;

use super::rtsplay::QueuedBuild;
use super::Game;
use crate::ingame::QueueAction;

/// What a save keeps of the queue of one map: the plans still waiting and the sites the queue
/// started (building indices, which a save keeps).
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct PlanRecord {
    pub waiting: Vec<QueuedBuild>,
    pub sites: Vec<u16>,
}

impl PlanRecord {
    pub fn is_empty(&self) -> bool {
        self.waiting.is_empty() && self.sites.is_empty()
    }

    /// The record's bytes: `u16` plan count, then `u8 kind, u16 x, u16 y, u16 angle` each, then
    /// `u16` site count and the `u16` indices.
    pub fn encode(&self, out: &mut Vec<u8>) {
        let count = |n: usize| u16::try_from(n).unwrap_or(u16::MAX);
        out.extend_from_slice(&count(self.waiting.len()).to_le_bytes());
        for plan in self.waiting.iter().take(usize::from(u16::MAX)) {
            out.push(plan.kind);
            out.extend_from_slice(&plan.cell.x.to_le_bytes());
            out.extend_from_slice(&plan.cell.y.to_le_bytes());
            out.extend_from_slice(&plan.angle.to_le_bytes());
        }
        out.extend_from_slice(&count(self.sites.len()).to_le_bytes());
        for site in self.sites.iter().take(usize::from(u16::MAX)) {
            out.extend_from_slice(&site.to_le_bytes());
        }
    }

    /// The inverse of [`PlanRecord::encode`] from the front of `bytes`: the record and what is
    /// left. `None` for a cut record (the save is not trusted).
    pub fn decode(bytes: &[u8]) -> Option<(PlanRecord, &[u8])> {
        let mut rest = bytes;
        let mut take = |n: usize| -> Option<&[u8]> {
            let (head, tail) = rest.split_at_checked(n)?;
            rest = tail;
            Some(head)
        };
        let word = |b: &[u8]| -> Option<u16> { Some(u16::from_le_bytes(b.try_into().ok()?)) };
        let plans = usize::from(word(take(2)?)?);
        let mut waiting = Vec::new();
        for _ in 0..plans {
            let kind = *take(1)?.first()?;
            let x = word(take(2)?)?;
            let y = word(take(2)?)?;
            let angle = word(take(2)?)?;
            waiting.push(QueuedBuild {
                kind,
                cell: Cell::new(x, y),
                angle,
            });
        }
        let count = usize::from(word(take(2)?)?);
        let mut sites = Vec::new();
        for _ in 0..count {
            sites.push(word(take(2)?)?);
        }
        Some((PlanRecord { waiting, sites }, rest))
    }
}

impl Game {
    /// The queue row's places: the sites the queue started that still stand under construction,
    /// then the waiting plans.
    pub fn queue_items(&self) -> Vec<QueueItem> {
        let mut items = Vec::new();
        for id in &self.rts.queue_sites {
            let Some(record) = self.world.rts.records.get(id) else {
                continue;
            };
            items.push(QueueItem {
                kind: record.kind,
                icon: self.building_icon(record.kind),
                name: self.rts.texts.building(record.kind),
                progress: Some(record.progress()),
                builders: u8::try_from(self.world.site_builders(*id)).unwrap_or(u8::MAX),
                places: self.world.site_crew(*id, record.kind),
            });
        }
        for plan in &self.rts.build_queue {
            items.push(QueueItem {
                kind: plan.kind,
                icon: self.building_icon(plan.kind),
                name: self.rts.texts.building(plan.kind),
                progress: None,
                builders: 0,
                places: 0,
            });
        }
        items
    }

    /// How many of the queue's plans each race button's board holds (the order of `tabs`).
    pub(super) fn queue_tab_counts(&self, tabs: &[u8], items: &[QueueItem]) -> Vec<u16> {
        let player = self.player();
        tabs.iter()
            .map(|race| {
                let plans = self.world.building_plans(player, *race);
                let n = items.iter().filter(|i| plans.contains(&i.kind)).count();
                u16::try_from(n).unwrap_or(u16::MAX)
            })
            .collect()
    }

    /// Drop the started sites that no longer count: finished, destroyed, fallen or not the
    /// player's any more (a site that was never the queue's own is not here).
    pub(super) fn prune_queue_sites(&mut self) {
        let player = self.player();
        let world = &self.world;
        self.rts.queue_sites.retain(|id| {
            world.rts.records.get(id).is_some_and(|r| {
                r.owner == player && !r.is_complete() && r.health > 0 && !world.building_fallen(*id)
            })
        });
    }

    /// Remember the site the queue just started, in start order.
    pub(super) fn note_queue_site(&mut self, building: u16) {
        if !self.rts.queue_sites.contains(&building) {
            self.rts.queue_sites.push(building);
        }
    }

    /// The kind, cell and angle of queue place `slot`: a site's record or a waiting plan.
    pub fn queue_slot_target(&self, slot: usize) -> Option<(u8, Cell, u16)> {
        let sites = self.rts.queue_sites.len();
        if let Some(id) = self.rts.queue_sites.get(slot) {
            let r = self.world.rts.records.get(id)?;
            return Some((r.kind, r.cell, r.angle));
        }
        let plan = self.rts.build_queue.get(slot.checked_sub(sites)?)?;
        Some((plan.kind, plan.cell, plan.angle))
    }

    /// The queue place the pointer is over in the build menu, when it is up.
    pub fn queue_hover_slot(&self) -> Option<usize> {
        self.ui
            .as_ref()
            .and_then(|ui| ui.queue_slot_under_pointer())
    }

    /// The plan or site under the pointer's queue place, for the ring the map draws on it: the
    /// building's own mouse-over ring (ours: the hover highlight of the queue row).
    pub(super) fn queue_hover_target(&self) -> Option<(u8, Cell, u16)> {
        self.queue_slot_target(self.queue_hover_slot()?)
    }

    /// Right click on a queue place: take that plan back. A waiting plan leaves the queue (its
    /// ghost goes with it); a started site is cancelled by the ordinary destroy command, which
    /// refunds the unpaid share of its cost.
    pub fn cancel_queue_slot(&mut self, slot: usize) -> bool {
        let sites = self.rts.queue_sites.len();
        let player = self.player();
        let line = if slot < sites {
            let building = self.rts.queue_sites.remove(slot);
            let kind = self.world.rts.records.get(&building).map_or(0, |r| r.kind);
            self.queue(sf_game::Command::DestroyBuilding { player, building });
            format!("{}: the site is cancelled", self.rts.texts.building(kind))
        } else {
            let Some(plan) = slot
                .checked_sub(sites)
                .and_then(|i| self.rts.build_queue.remove(i))
            else {
                return false;
            };
            format!(
                "{}: queued plan cancelled ({} waiting)",
                self.rts.texts.building(plan.kind),
                self.rts.build_queue.len()
            )
        };
        self.rts.note = line.clone();
        self.notice(&line);
        self.set_build_menu_view();
        self.refresh_rts();
        true
    }

    /// Move the waiting plan at place `from` to place `to` (a press on one place released over
    /// another). Only waiting plans move: a started site has left the queue's order. The queue is
    /// the window's own state, so the move is no command and no peer sees it.
    pub fn move_queue_plan(&mut self, from: usize, to: usize) -> bool {
        let sites = self.rts.queue_sites.len();
        let (Some(from), Some(to)) = (from.checked_sub(sites), to.checked_sub(sites)) else {
            self.rts.note = "A started site cannot be moved in the queue".into();
            return false;
        };
        if from == to || from >= self.rts.build_queue.len() || to >= self.rts.build_queue.len() {
            return false;
        }
        let Some(plan) = self.rts.build_queue.remove(from) else {
            return false;
        };
        self.rts.build_queue.insert(to, plan);
        self.set_build_menu_view();
        true
    }

    /// Look at queue place `slot`: the camera centres on its ghost or site.
    pub fn centre_on_queue_slot(&mut self, slot: usize) -> bool {
        let Some((_, cell, _)) = self.queue_slot_target(slot) else {
            return false;
        };
        self.centre_camera_on(cell);
        true
    }

    /// Put the camera over a cell (the minimap's centre request, the queue row's click).
    pub(crate) fn centre_camera_on(&mut self, cell: Cell) {
        if self.camera.third_person {
            // The follow camera lets go of the hero (draft, as the minimap's centre request).
            self.camera.leave_third_person(None);
        }
        self.camera.target = [
            f32::from(cell.x) * sf_render::std_camera::CELL_SIZE,
            f32::from(cell.y) * sf_render::std_camera::CELL_SIZE,
        ];
    }

    /// The minimap's plan marks follow the waiting plans: set every tick, so a plan the queue
    /// dropped while the menu was closed leaves no mark.
    pub(super) fn sync_plan_marks(&mut self) {
        let marks: Vec<(u16, u16)> = self
            .rts
            .build_queue
            .iter()
            .map(|q| (q.cell.x, q.cell.y))
            .collect();
        if let Some(ui) = self.ui.as_mut() {
            ui.set_plan_marks(marks);
        }
    }

    /// What the queue row's clicks ask.
    pub(super) fn queue_action(&mut self, action: QueueAction) {
        match action {
            QueueAction::Centre(slot) => {
                self.centre_on_queue_slot(slot);
            }
            QueueAction::Move { from, to } => {
                self.move_queue_plan(from, to);
            }
        }
    }

    /// The queue as a save keeps it.
    pub fn plan_record(&self) -> PlanRecord {
        PlanRecord {
            waiting: self.rts.build_queue.iter().copied().collect(),
            sites: self.rts.queue_sites.clone(),
        }
    }

    /// Take a saved queue back (a load, or the arrival on a map whose queue was kept): the plans
    /// wait again with their ghosts, the sites are the queue's again when they still stand. A
    /// plan whose site is no longer free is dropped by the queue's own start check.
    pub fn restore_plan_record(&mut self, record: PlanRecord) {
        self.rts.build_queue = record.waiting.into_iter().collect();
        self.rts.queue_sites = record.sites;
        self.prune_queue_sites();
        self.set_build_menu_view();
    }
}

#[cfg(test)]
#[allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::indexing_slicing
)]
mod tests {
    use super::*;

    #[test]
    fn a_plan_record_survives_its_bytes_and_a_cut_one_is_refused() {
        let record = PlanRecord {
            waiting: vec![
                QueuedBuild {
                    kind: 13,
                    cell: Cell::new(190, 297),
                    angle: 90,
                },
                QueuedBuild {
                    kind: 4,
                    cell: Cell::new(5, 6),
                    angle: 0,
                },
            ],
            sites: vec![7, 9],
        };
        let mut bytes = Vec::new();
        record.encode(&mut bytes);
        bytes.push(0xEE);
        let (read, rest) = PlanRecord::decode(&bytes).expect("reads");
        assert_eq!(read, record);
        assert_eq!(rest, &[0xEE]);
        assert!(PlanRecord::decode(&bytes[..4]).is_none());
        assert!(PlanRecord::decode(&[]).is_none());
        let mut empty = Vec::new();
        PlanRecord::default().encode(&mut empty);
        assert_eq!(empty, vec![0, 0, 0, 0]);
    }
}
