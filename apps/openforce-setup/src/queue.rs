// SPDX-License-Identifier: GPL-3.0-or-later
//! The import / install queue: the mods the installer works through, one at a time, in the
//! order they were added.
//!
//! A single import from the mod list no longer runs at once: it joins this queue. **Import
//! mods** runs the queue; **Install** runs the asset stages and then the queue. **Stop** lets
//! the item being converted end cleanly (its converted part is kept) and starts no further
//! item; the next run resumes with that item and the ones still waiting.
//!
//! Plain data, no threads: the page's worker drives it (`browser::Extras`).

use std::path::PathBuf;

/// Where an item stands.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ItemState {
    /// Waiting for its turn.
    Waiting,
    /// Being converted now.
    Running,
    /// Finished; the text says what was made.
    Done(String),
    /// Could not be imported; the text says why. Not run again by itself.
    Failed(String),
    /// Stopped while converting: the next run takes it up again.
    Stopped,
}

impl ItemState {
    /// The word in the list.
    pub fn word(&self) -> &'static str {
        match self {
            ItemState::Waiting => "waiting",
            ItemState::Running => "converting",
            ItemState::Done(_) => "done",
            ItemState::Failed(_) => "FAILED",
            ItemState::Stopped => "stopped - resumes on the next run",
        }
    }
}

/// One mod in the queue.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Item {
    pub id: u64,
    /// The folder, archive or package to import.
    pub path: PathBuf,
    /// The id the mod gets (`workshop-<item>` or the file's name).
    pub hint: String,
    /// The name shown in the list.
    pub label: String,
    pub state: ItemState,
}

/// The queue and whether a run is going through it.
#[derive(Clone, Debug, Default)]
pub struct Queue {
    items: Vec<Item>,
    next_id: u64,
    running: bool,
}

impl Queue {
    pub fn items(&self) -> &[Item] {
        &self.items
    }

    pub fn is_empty(&self) -> bool {
        self.items.is_empty()
    }

    /// A run is going through the queue (an item may be converting, or the next is about to).
    pub fn running(&self) -> bool {
        self.running
    }

    /// Items a run would convert: waiting or stopped.
    pub fn pending(&self) -> usize {
        self.items
            .iter()
            .filter(|i| matches!(i.state, ItemState::Waiting | ItemState::Stopped))
            .count()
    }

    /// The item being converted.
    pub fn current(&self) -> Option<&Item> {
        self.items.iter().find(|i| i.state == ItemState::Running)
    }

    /// Add a mod at the end. An item already waiting or stopped with the same hint is not added
    /// twice (its path is refreshed); a finished or failed one is replaced by the new request.
    /// The id of the item.
    pub fn push(&mut self, path: PathBuf, hint: String, label: String) -> u64 {
        if let Some(item) = self.items.iter_mut().find(|i| {
            i.hint == hint
                && matches!(
                    i.state,
                    ItemState::Waiting | ItemState::Stopped | ItemState::Running
                )
        }) {
            if item.state != ItemState::Running {
                item.path = path;
            }
            return item.id;
        }
        self.items.retain(|i| {
            !(i.hint == hint && matches!(i.state, ItemState::Done(_) | ItemState::Failed(_)))
        });
        self.next_id += 1;
        let id = self.next_id;
        self.items.push(Item {
            id,
            path,
            hint,
            label,
            state: ItemState::Waiting,
        });
        id
    }

    /// Start a run: stopped items wait again, in their place. `false` when nothing is pending.
    pub fn run(&mut self) -> bool {
        for item in &mut self.items {
            if item.state == ItemState::Stopped {
                item.state = ItemState::Waiting;
            }
        }
        self.running = self.pending() > 0;
        self.running
    }

    /// The next item of a run, marked as converting. `None` (and the run over) when the queue is
    /// not running, an item is still converting, or nothing waits.
    pub fn next(&mut self) -> Option<Item> {
        if !self.running || self.current().is_some() {
            return None;
        }
        let Some(item) = self
            .items
            .iter_mut()
            .find(|i| i.state == ItemState::Waiting)
        else {
            self.running = false;
            return None;
        };
        item.state = ItemState::Running;
        Some(item.clone())
    }

    /// An item ended: `Ok(text)` made a mod, `Err(text)` did not; `stopped` says it was ended by
    /// Stop (it keeps its place and resumes on the next run).
    pub fn finish(&mut self, id: u64, result: Result<String, String>, stopped: bool) {
        if let Some(item) = self.items.iter_mut().find(|i| i.id == id) {
            item.state = match (result, stopped) {
                (_, true) => ItemState::Stopped,
                (Ok(text), false) => ItemState::Done(text),
                (Err(text), false) => ItemState::Failed(text),
            };
        }
        if self.pending_waiting() == 0 {
            self.running = false;
        }
    }

    fn pending_waiting(&self) -> usize {
        self.items
            .iter()
            .filter(|i| i.state == ItemState::Waiting)
            .count()
    }

    /// Stop: no further item starts. The converting item ends through [`Queue::finish`].
    pub fn stop(&mut self) {
        self.running = false;
    }

    /// Take an item out. A converting one cannot be taken out (`false`).
    pub fn remove(&mut self, id: u64) -> bool {
        let before = self.items.len();
        self.items
            .retain(|i| !(i.id == id && i.state != ItemState::Running));
        self.items.len() != before
    }

    /// Drop the finished and failed items from the list.
    pub fn clear_ended(&mut self) {
        self.items
            .retain(|i| !matches!(i.state, ItemState::Done(_) | ItemState::Failed(_)));
    }

    /// One line for the status: "2 of 5 imported, 1 converting".
    pub fn summary(&self) -> String {
        let done = self
            .items
            .iter()
            .filter(|i| matches!(i.state, ItemState::Done(_)))
            .count();
        format!(
            "{done} of {} imported, {} waiting",
            self.items.len(),
            self.pending()
        )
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

    fn queue(names: &[&str]) -> Queue {
        let mut q = Queue::default();
        for n in names {
            q.push(PathBuf::from(n), format!("h-{n}"), (*n).to_string());
        }
        q
    }

    #[test]
    fn items_run_in_the_order_they_were_added() {
        let mut q = queue(&["a", "b", "c"]);
        assert_eq!(q.pending(), 3);
        assert!(!q.running());
        // Nothing starts before a run is asked for.
        assert!(q.next().is_none());
        assert!(q.run());
        let mut order = Vec::new();
        while let Some(item) = q.next() {
            order.push(item.label.clone());
            // One at a time: the next one does not start while this one converts.
            assert!(q.next().is_none());
            q.finish(item.id, Ok(format!("made {}", item.label)), false);
        }
        assert_eq!(order, ["a", "b", "c"]);
        assert!(!q.running(), "the run is over when nothing waits");
        assert!(q
            .items()
            .iter()
            .all(|i| matches!(i.state, ItemState::Done(_))));
        assert_eq!(q.summary(), "3 of 3 imported, 0 waiting");
    }

    #[test]
    fn a_failed_item_does_not_stop_the_rest_and_is_not_run_again() {
        let mut q = queue(&["a", "b"]);
        q.run();
        let a = q.next().unwrap();
        q.finish(a.id, Err("not a mod".to_string()), false);
        let b = q.next().unwrap();
        assert_eq!(b.label, "b");
        q.finish(b.id, Ok("ok".to_string()), false);
        assert!(!q.running());
        assert!(matches!(q.items()[0].state, ItemState::Failed(_)));
        // Another run has nothing to do: the failed item needs to be added again.
        assert!(!q.run());
        q.push(PathBuf::from("a2"), "h-a".to_string(), "a".to_string());
        assert_eq!(q.items().len(), 2, "the failed entry is replaced");
        assert!(q.run());
    }

    #[test]
    fn stop_ends_the_current_item_and_starts_no_other() {
        let mut q = queue(&["a", "b", "c"]);
        q.run();
        let a = q.next().unwrap();
        q.finish(a.id, Ok("ok".to_string()), false);
        let b = q.next().unwrap();
        q.stop();
        assert!(!q.running());
        // The converting item is still shown as converting until it ends.
        assert_eq!(q.current().unwrap().label, "b");
        assert!(q.next().is_none());
        q.finish(b.id, Err("stopped".to_string()), true);
        assert_eq!(q.items()[1].state, ItemState::Stopped);
        assert_eq!(q.items()[2].state, ItemState::Waiting);
        assert!(q.next().is_none(), "stopped means stopped");
    }

    #[test]
    fn a_new_run_resumes_with_the_stopped_item_and_skips_the_done_ones() {
        let mut q = queue(&["a", "b", "c"]);
        q.run();
        let a = q.next().unwrap();
        q.finish(a.id, Ok("ok".to_string()), false);
        let b = q.next().unwrap();
        q.stop();
        q.finish(b.id, Err("stopped".to_string()), true);
        assert_eq!(q.pending(), 2);
        assert!(q.run());
        let mut order = Vec::new();
        while let Some(item) = q.next() {
            order.push(item.label.clone());
            q.finish(item.id, Ok("ok".to_string()), false);
        }
        assert_eq!(
            order,
            ["b", "c"],
            "a is not converted again; b resumes first"
        );
    }

    #[test]
    fn an_item_is_queued_once_and_a_running_one_cannot_be_removed() {
        let mut q = queue(&["a", "b"]);
        let again = q.push(PathBuf::from("a-new"), "h-a".to_string(), "a".to_string());
        assert_eq!(q.items().len(), 2);
        assert_eq!(again, q.items()[0].id);
        assert_eq!(q.items()[0].path, PathBuf::from("a-new"));
        q.run();
        let a = q.next().unwrap();
        assert!(!q.remove(a.id));
        let b_id = q.items()[1].id;
        assert!(q.remove(b_id));
        assert_eq!(q.items().len(), 1);
        q.finish(a.id, Ok("ok".to_string()), false);
        q.clear_ended();
        assert!(q.is_empty());
    }

    #[test]
    fn an_empty_run_does_not_start() {
        let mut q = Queue::default();
        assert!(!q.run());
        assert!(!q.running());
        assert!(q.next().is_none());
    }
}
