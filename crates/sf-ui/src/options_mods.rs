// SPDX-License-Identifier: GPL-3.0-or-later
//! The options the loaded mods offer, as rows of the settings dialog's Mods tab (ours, r70,
//! MOD-OPT-01): a mod's `sfmod.json` options are listed under the tab's own rows - a switch is a
//! checkbox, a choice a drop-down, a number a slider - and stored as `Mods.<mod id>.<key>` like
//! the Mods page did. The app registers them once ([`set_mod_options`]); the dialog reads the
//! registry through [`rows`].

use std::collections::BTreeMap;
use std::sync::Mutex;

use crate::modspage::{ModsEntry, RowKind};
use crate::options::{Honour, Kind, List, Spec};

/// The mode page the rows go on (the Mods tab) and the row they start at (after the tab's own).
pub const MODE: u8 = 4;
const FIRST_ROW: u8 = 1;
/// The most rows the tab shows (two columns of eight, less the tab's own).
pub const MAX_ROWS: usize = 16 - FIRST_ROW as usize;
/// The label ids of the registered texts: `LABEL_BASE + n`.
const LABEL_BASE: u16 = 0xF200;

#[derive(Default)]
struct Registry {
    /// The rows in order.
    rows: Vec<&'static Spec>,
    /// Each distinct option (by key, kind and default) once, so a re-registration leaks nothing.
    interned: BTreeMap<String, &'static Spec>,
    /// The label texts by id offset.
    labels: Vec<&'static str>,
    /// The entry label ids of each choice list.
    choices: Vec<&'static [u16]>,
}

static REGISTRY: Mutex<Option<Registry>> = Mutex::new(None);

fn with<T>(f: impl FnOnce(&mut Registry) -> T) -> Option<T> {
    let mut guard = REGISTRY.lock().ok()?;
    Some(f(guard.get_or_insert_with(Registry::default)))
}

fn leak(text: &str) -> &'static str {
    Box::leak(text.to_string().into_boxed_str())
}

fn label_id(reg: &mut Registry, text: &str) -> u16 {
    let n = reg.labels.len();
    reg.labels.push(leak(text));
    LABEL_BASE.saturating_add(u16::try_from(n).unwrap_or(0))
}

/// Register the options of the active mods (replaces the earlier registration).
pub fn set_mod_options(entries: &[ModsEntry]) {
    let _ = with(|reg| {
        let mut rows = Vec::new();
        for option in entries.iter().flat_map(|e| e.options.iter()) {
            if rows.len() >= MAX_ROWS {
                break;
            }
            let index = u8::try_from(rows.len()).unwrap_or(0);
            let identity = format!(
                "{}|{:?}|{}|{}",
                option.key, option.kind, option.default, index
            );
            if let Some(spec) = reg.interned.get(&identity) {
                rows.push(*spec);
                continue;
            }
            let label = label_id(reg, &option.label);
            let kind = match &option.kind {
                RowKind::Bool => Kind::Check,
                RowKind::Int { min, max } => Kind::Slider {
                    min: *min,
                    max: *max,
                },
                RowKind::Choice(names) => {
                    let ids: Vec<u16> = names.iter().map(|n| label_id(reg, n)).collect();
                    let slot = u16::try_from(reg.choices.len()).unwrap_or(0);
                    reg.choices.push(Box::leak(ids.into_boxed_slice()));
                    Kind::Choice(List::Mod(slot))
                }
            };
            let spec: &'static Spec = Box::leak(Box::new(Spec {
                mode: MODE,
                row: FIRST_ROW + index,
                section: "Mods",
                key: leak(&option.key),
                label,
                tip: 0,
                kind,
                default: option.default,
                honour: Honour::Now,
            }));
            reg.interned.insert(identity, spec);
            rows.push(spec);
        }
        reg.rows = rows;
    });
}

/// The registered rows, in order.
pub fn rows() -> Vec<&'static Spec> {
    with(|reg| reg.rows.clone()).unwrap_or_default()
}

/// The text of a registered label id.
pub fn label_text(id: u16) -> Option<&'static str> {
    let n = usize::from(id.checked_sub(LABEL_BASE)?);
    with(|reg| reg.labels.get(n).copied()).flatten()
}

/// The entry label ids of choice list `slot`.
pub fn choice_entries(slot: u16) -> &'static [u16] {
    with(|reg| reg.choices.get(usize::from(slot)).copied())
        .flatten()
        .unwrap_or(&[])
}
