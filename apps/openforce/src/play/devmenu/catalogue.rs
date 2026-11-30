// SPDX-License-Identifier: GPL-3.0-or-later
//! The dev menu's pick lists: the spawnable units and the maps that exist, each with its
//! human-readable name (OWNER-FINDINGS round 40, J2 items 3-5). A list is sorted by id and only
//! holds entries that can really be used: a unit the unit table builds a figure for, a map whose
//! `.map` file the install has. The rows step through these lists, so an invalid id is never
//! chosen; a headless world without a unit table falls back to stepping the raw number.

/// One entry of a pick list: the id the command uses and the human-readable name (empty when the
/// data names none).
#[derive(Clone, Debug, PartialEq, Eq)]
pub(in crate::play) struct Pick {
    pub(super) id: u32,
    pub(super) name: String,
}

/// Whether `id` is a valid entry of `list`.
pub(super) fn contains(list: &[Pick], id: u32) -> bool {
    list.binary_search_by_key(&id, |p| p.id).is_ok()
}

/// The name of the entry with `id`, if the list names one.
fn name_of(list: &[Pick], id: u32) -> Option<&str> {
    let at = list.binary_search_by_key(&id, |p| p.id).ok()?;
    list.get(at)
        .map(|p| p.name.as_str())
        .filter(|n| !n.is_empty())
}

/// The first entry (in id order) whose name holds `query`, ignoring case; none for an empty query.
pub(super) fn find_name(list: &[Pick], query: &str) -> Option<u32> {
    let query = query.trim().to_lowercase();
    if query.is_empty() {
        return None;
    }
    list.iter()
        .find(|p| p.name.to_lowercase().contains(&query))
        .map(|p| p.id)
}

/// The entry that typed text names: a number is an id (valid entries only), anything else is a
/// name to search for.
pub(super) fn typed(list: &[Pick], text: &str) -> Option<u32> {
    match text.trim().parse::<u32>() {
        Ok(id) => contains(list, id).then_some(id),
        Err(_) => find_name(list, text),
    }
}

/// The value text of a pick row: `id (Name)`, the name in brackets only when the data has one.
pub(super) fn label(list: &[Pick], id: u32) -> String {
    match name_of(list, id) {
        Some(name) => format!("{id} ({name})"),
        None => format!("{id}"),
    }
}

/// Step `id` to the next (`dir > 0`) or previous valid entry of `list`, clamped at the ends.
/// Without a list the raw id moves by one (the headless fallback).
pub(super) fn step(list: &[Pick], id: f32, dir: i32) -> f32 {
    if list.is_empty() {
        return id + dir as f32;
    }
    let cur = id.max(0.0) as i64;
    // `first` is the first entry with an id above `cur`.
    let first = list.partition_point(|p| i64::from(p.id) <= cur);
    let index = if dir > 0 {
        first.min(list.len() - 1)
    } else {
        // The previous entry: skip `cur` itself when the list holds it.
        let held = first > 0 && list.get(first - 1).is_some_and(|p| i64::from(p.id) == cur);
        first.saturating_sub(if held { 2 } else { 1 })
    };
    list.get(index).map_or(id, |p| p.id as f32)
}

/// The entry a slider fraction `0..1` names.
pub(super) fn at_frac(list: &[Pick], frac: f32) -> Option<u32> {
    if list.is_empty() {
        return None;
    }
    let last = list.len() - 1;
    let at = (frac.clamp(0.0, 1.0) * last as f32).round() as usize;
    list.get(at.min(last)).map(|p| p.id)
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::indexing_slicing)]
mod tests {
    use super::*;

    fn list() -> Vec<Pick> {
        [(10, "Ant"), (40, "Bee"), (41, ""), (90, "Cow")]
            .into_iter()
            .map(|(id, name)| Pick {
                id,
                name: name.to_string(),
            })
            .collect()
    }

    #[test]
    fn stepping_lands_on_valid_ids_and_clamps_at_the_ends() {
        let l = list();
        assert_eq!(step(&l, 10.0, 1), 40.0, "the next valid id");
        assert_eq!(step(&l, 41.0, 1), 90.0, "a gap is skipped");
        assert_eq!(step(&l, 90.0, 1), 90.0, "the last id holds");
        assert_eq!(step(&l, 90.0, -1), 41.0);
        assert_eq!(
            step(&l, 41.0, -1),
            40.0,
            "the id itself is skipped going back"
        );
        assert_eq!(step(&l, 10.0, -1), 10.0, "the first id holds");
        // A value not in the list lands on the neighbour it would step to.
        assert_eq!(step(&l, 30.0, 1), 40.0);
        assert_eq!(step(&l, 30.0, -1), 10.0);
        // Without a catalogue the raw number moves by one (the headless fallback).
        assert_eq!(step(&[], 30.0, 1), 31.0);
        assert_eq!(step(&[], 30.0, -1), 29.0);
    }

    #[test]
    fn a_slider_fraction_lands_on_an_entry() {
        let l = list();
        assert_eq!(at_frac(&l, 0.0), Some(10));
        assert_eq!(at_frac(&l, 1.0), Some(90));
        assert_eq!(at_frac(&l, 0.5), Some(41), "the middle entry");
        assert_eq!(at_frac(&[], 0.5), None);
    }

    #[test]
    fn the_label_names_the_entry() {
        let l = list();
        assert_eq!(label(&l, 10), "10 (Ant)");
        assert_eq!(label(&l, 41), "41", "a nameless entry shows the id only");
        assert_eq!(label(&l, 7), "7", "an unknown id shows the id only");
        assert!(contains(&l, 40));
        assert!(!contains(&l, 39));
    }

    #[test]
    fn a_name_search_finds_the_first_entry_that_holds_it() {
        let l = vec![
            Pick {
                id: 3,
                name: "Ring of Might".to_string(),
            },
            Pick {
                id: 9,
                name: "Scroll of Mighty Blow".to_string(),
            },
        ];
        assert_eq!(
            find_name(&l, "might"),
            Some(3),
            "ignores case, first id wins"
        );
        assert_eq!(find_name(&l, "  BLOW "), Some(9));
        assert_eq!(find_name(&l, ""), None);
        assert_eq!(find_name(&l, "sword"), None);
        assert_eq!(typed(&l, "9"), Some(9), "a number is an id");
        assert_eq!(typed(&l, "4"), None, "an unlisted id is not taken");
        assert_eq!(typed(&l, "ring"), Some(3), "a word is a name");
    }
}
