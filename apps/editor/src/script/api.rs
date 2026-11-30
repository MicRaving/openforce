// SPDX-License-Identifier: GPL-3.0-or-later
//! The game's script API, indexed for completion.
//!
//! The names come from `sf_script::surface::SURFACE`, the register of 757 declarations (443
//! class methods across 49 classes and 314 free functions), so the editor offers exactly what the
//! engine registers and nothing it invents. An entry's family is its class, or `global` for a free
//! function. Its arity is the observed count from the official scripts' call sites where one is
//! recorded, else whatever `sf_script` knows for the name.

use super::events::{EVENTS, EVENT_CALLS};
use sf_script::surface::{SurfaceEntry, SURFACE};
use sf_script::{host, observed, Arity};

/// The family of a free function.
pub const GLOBAL_FAMILY: &str = "global";
/// The family of a planned event id (`figure.damage`): its name is already the whole entry.
pub const EVENT_FAMILY: &str = "event";
/// The family of the planned `Events` functions.
pub const EVENTS_FAMILY: &str = "Events";

/// One completable name.
#[derive(Debug, Clone, PartialEq)]
pub struct ApiEntry {
    /// The bare name, as the scripts spell it after `:` or `.`.
    pub name: &'static str,
    /// The class name, [`GLOBAL_FAMILY`], [`EVENT_FAMILY`] or [`EVENTS_FAMILY`].
    pub family: &'static str,
    pub arity: Arity,
    /// One line for the completion popup: the family, the arity and the entry's address, or for a
    /// planned entry, its phase and what it reports.
    pub doc: String,
    /// True for the EVENTS-01 surface, which the game does not register yet.
    pub planned: bool,
}

impl ApiEntry {
    fn from_surface(e: &SurfaceEntry) -> Self {
        let arity = observed::observed_arity(e.name).unwrap_or_else(|| host::arity_of(e.name));
        let family = e.class.unwrap_or(GLOBAL_FAMILY);
        let doc = format!(
            "{family}, {} argument(s), 0x{:08X}",
            arity.describe(),
            e.address
        );
        ApiEntry {
            name: e.name,
            family,
            arity,
            doc,
            planned: false,
        }
    }

    /// `Class.name` for a method, `name` for a free function or a planned event id.
    pub fn qualified(&self) -> String {
        if self.family == GLOBAL_FAMILY || self.family == EVENT_FAMILY {
            self.name.to_string()
        } else {
            format!("{}.{}", self.family, self.name)
        }
    }
}

/// The planned EVENTS-01 entries: the `Events` functions, then every event id.
fn planned_entries() -> Vec<ApiEntry> {
    let calls = EVENT_CALLS.iter().map(|&(name, what)| ApiEntry {
        name,
        family: EVENTS_FAMILY,
        arity: Arity::unrecovered(),
        // The `Events` functions are registered with the bus (`Events.On` and the rest).
        doc: format!("live - the game registers it: {what}"),
        planned: false,
    });
    let events = EVENTS.iter().map(|e| {
        let live = super::events::is_live(e.id);
        let doc = if live {
            let phases = if super::events::has_before(e.id) {
                "before and after"
            } else {
                "after only"
            };
            format!(
                "live - the game dispatches it ({phases}; spec {}): {}",
                e.phase, e.what
            )
        } else {
            format!("planned - not in the game yet ({}): {}", e.phase, e.what)
        };
        ApiEntry {
            name: e.id,
            family: EVENT_FAMILY,
            arity: Arity::unrecovered(),
            doc,
            planned: !live,
        }
    });
    calls.chain(events).collect()
}

/// The index of every declared name, in register order, then the planned surface.
#[derive(Debug, Clone)]
pub struct ApiIndex {
    entries: Vec<ApiEntry>,
    planned: Vec<ApiEntry>,
}

impl Default for ApiIndex {
    fn default() -> Self {
        Self::new()
    }
}

impl ApiIndex {
    /// The index of the engine's register, with the planned event surface after it.
    pub fn new() -> Self {
        ApiIndex {
            entries: SURFACE.iter().map(ApiEntry::from_surface).collect(),
            planned: planned_entries(),
        }
    }

    /// The register's entries (the planned surface is in [`ApiIndex::planned`]).
    pub fn entries(&self) -> &[ApiEntry] {
        &self.entries
    }

    /// The planned EVENTS-01 entries, which the game does not register yet.
    pub fn planned(&self) -> &[ApiEntry] {
        &self.planned
    }

    pub fn len(&self) -> usize {
        self.entries.len()
    }

    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }

    /// The entry whose bare name is exactly `name`, the first in register order.
    pub fn find(&self, name: &str) -> Option<&ApiEntry> {
        self.entries.iter().find(|e| e.name == name)
    }

    /// Up to `limit` entries completing `prefix`, case-insensitively, in a stable order: entries
    /// whose name or qualified name starts with the prefix first, then those that contain it,
    /// each group in register order. An empty prefix offers the register from its start.
    pub fn complete(&self, prefix: &str, limit: usize) -> Vec<&ApiEntry> {
        if limit == 0 {
            return Vec::new();
        }
        let p = prefix.to_ascii_lowercase();
        let mut starts = Vec::new();
        let mut inside = Vec::new();
        for e in self.entries.iter().chain(self.planned.iter()) {
            if starts.len() >= limit {
                break;
            }
            let name = e.name.to_ascii_lowercase();
            let qualified = e.qualified().to_ascii_lowercase();
            if name.starts_with(&p) || qualified.starts_with(&p) {
                starts.push(e);
            } else if inside.len() < limit && (name.contains(&p) || qualified.contains(&p)) {
                inside.push(e);
            }
        }
        let room = limit.saturating_sub(starts.len());
        starts.extend(inside.into_iter().take(room));
        starts
    }
}

/// The identifier characters immediately before the byte offset `cursor` in `text`: the word
/// being typed, which is what completion matches. Empty when the cursor follows a non-identifier
/// character or sits inside a character.
pub fn prefix_at(text: &str, cursor: usize) -> &str {
    let mut end = cursor.min(text.len());
    while !text.is_char_boundary(end) {
        end -= 1;
    }
    let head = text.get(..end).unwrap_or("");
    let start = head
        .char_indices()
        .rev()
        .find(|(_, c)| !(c.is_ascii_alphanumeric() || *c == '_'))
        .map_or(0, |(i, c)| i + c.len_utf8());
    head.get(start..).unwrap_or("")
}

#[cfg(test)]
mod tests {
    use super::*;
    use sf_script::surface::SURFACE_ENTRIES;

    #[test]
    fn index_holds_the_whole_register() {
        let idx = ApiIndex::new();
        assert_eq!(idx.len(), SURFACE_ENTRIES);
        assert!(!idx.is_empty());
        let globals = idx
            .entries()
            .iter()
            .filter(|e| e.family == GLOBAL_FAMILY)
            .count();
        assert_eq!(globals, sf_script::surface::SURFACE_FREE_FUNCTIONS);
    }

    #[test]
    fn every_entry_has_a_doc_with_its_address() {
        let idx = ApiIndex::new();
        for e in idx.entries() {
            assert!(e.doc.contains("0x"), "{} has no address in its doc", e.name);
            assert!(!e.name.is_empty());
        }
    }

    #[test]
    fn prefix_matches_come_before_substring_matches() {
        let idx = ApiIndex::new();
        let got = idx.complete("get", usize::MAX);
        let first_inside = got
            .iter()
            .position(|e| !e.name.to_ascii_lowercase().starts_with("get"));
        if let Some(cut) = first_inside {
            for e in &got[cut..] {
                assert!(
                    !e.name.to_ascii_lowercase().starts_with("get"),
                    "{} starts with the prefix but comes after a substring match",
                    e.name
                );
            }
        }
        // Each group keeps register order.
        let position = |name: &str| idx.entries().iter().position(|e| e.name == name);
        let starts: Vec<usize> = got
            .iter()
            .take_while(|e| e.name.to_ascii_lowercase().starts_with("get"))
            .filter_map(|e| position(e.name))
            .collect();
        assert!(starts.windows(2).all(|w| w[0] < w[1]));
    }

    #[test]
    fn completion_respects_limit_and_is_case_insensitive() {
        let idx = ApiIndex::new();
        assert!(idx.complete("", 0).is_empty());
        assert_eq!(idx.complete("", 5).len(), 5);
        let upper = idx.complete("GET", 20);
        let lower = idx.complete("get", 20);
        assert_eq!(upper.len(), lower.len());
        assert!(upper.len() <= 20);
    }

    #[test]
    fn qualified_names_complete_too() {
        let idx = ApiIndex::new();
        if let Some(method) = idx.entries().iter().find(|e| e.family != GLOBAL_FAMILY) {
            let q = method.qualified();
            let hits = idx.complete(&q, 10);
            assert!(hits
                .iter()
                .any(|e| e.name == method.name && e.family == method.family));
        }
    }

    #[test]
    fn the_event_surface_completes_and_is_live_from_the_dispatch_table() {
        let idx = ApiIndex::new();
        assert!(idx.entries().iter().all(|e| !e.planned));
        // Every id of the editor's list is in the game's dispatch table: none is planned.
        assert!(idx.planned().iter().all(|e| !e.planned));
        assert!(idx
            .planned()
            .iter()
            .filter(|e| e.family == EVENT_FAMILY)
            .all(|e| e.doc.starts_with("live - the game dispatches it")));
        let hits = idx.complete("Events.On", 5);
        let on = hits
            .iter()
            .find(|e| e.name == "On" && e.family == EVENTS_FAMILY)
            .expect("Events.On completes");
        assert!(!on.planned);
        assert_eq!(on.qualified(), "Events.On");
        assert!(on.doc.starts_with("live - the game registers it"));
        let damage = idx.complete("figure.damage", 5);
        let event = damage
            .iter()
            .find(|e| e.name == "figure.damage")
            .expect("the event id completes");
        assert_eq!(event.family, EVENT_FAMILY);
        assert_eq!(event.qualified(), "figure.damage");
        assert!(event.doc.contains("before"));
    }

    #[test]
    fn register_entries_say_their_family_and_arity() {
        let idx = ApiIndex::new();
        let free = idx
            .entries()
            .iter()
            .find(|e| e.family == GLOBAL_FAMILY)
            .expect("a free function");
        assert!(free.doc.starts_with("global, "));
        assert!(free.doc.contains("argument(s)"));
        assert!(!free.planned);
    }

    #[test]
    fn prefix_is_the_identifier_before_the_cursor() {
        assert_eq!(prefix_at("local x = Get", 13), "Get");
        assert_eq!(prefix_at("a.b", 3), "b");
        assert_eq!(prefix_at("foo(", 4), "");
        assert_eq!(prefix_at("ab_1", 4), "ab_1");
        // A cursor past the end clamps to it.
        assert_eq!(prefix_at("xy", 99), "xy");
        // Multi-byte characters end the word.
        assert_eq!(prefix_at("é_a", 4), "_a");
        // Inside a character, the cursor moves back to its start.
        assert_eq!(prefix_at("é", 1), "");
    }
}
