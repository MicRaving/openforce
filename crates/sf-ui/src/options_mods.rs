// SPDX-License-Identifier: GPL-3.0-or-later
//! The options the loaded mods offer, as sections of the settings dialog's Mods tab (ours,
//! MOD-OPT-01): one **collapsible section per active mod** (its name and version in the header),
//! one **one-line row per option** (a switch, a number or a choice), stored as `Mods.<id>.<key>`.
//! The full description of an option is the row's hover tooltip (`docs/MODS.md`).
//!
//! The rows are registered as [`Spec`]s, exactly what a tab's own row is, so the dialog's value,
//! click, drop-down and slider code serves them unchanged; this module adds the section headers the
//! tab orders them under and the descriptions its tooltips show. The app registers the sections
//! once ([`set_sections`]); the dialog reads them through [`sections`], [`rows`],
//! [`label_text`], [`description`] and [`choice_entries`].

use std::collections::BTreeMap;
use std::sync::Mutex;

use crate::modspage::RowKind;
use crate::options::{Honour, Kind, List, Spec};

/// The mode page the rows go on (the Mods tab).
pub const MODE: u8 = 4;
/// The `row` a registered option's spec starts at. The Mods tab's list lays its rows out by their
/// order in the section, not by this field (which only keeps a mod row out of the fixed grid's
/// row 0, the ragdoll row).
const FIRST_ROW: u8 = 1;
/// The most rows the tab lays out. A mod may offer at most 32 options and the tab scrolls, so this
/// only bounds a hostile registration (`AGENTS.md`, rule "No panics on input").
pub const MAX_ROWS: usize = 512;
/// The label ids of the registered texts: `LABEL_BASE + n`.
const LABEL_BASE: u16 = 0xF200;

/// One option of a mod as the app hands it to the registry.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct OptionSpec {
    /// The plain key, stored in `Mods.<mod id>.<key>`.
    pub key: String,
    /// The short one-line text the row shows.
    pub label: String,
    /// The full text the row's tooltip shows (empty: the label).
    pub description: String,
    pub kind: RowKind,
    pub default: i32,
}

/// One active mod's section.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SectionSpec {
    pub id: String,
    pub name: String,
    pub version: String,
    pub options: Vec<OptionSpec>,
}

/// Where a section lies in the tab's rows and what its header says.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SectionMeta {
    pub id: String,
    pub name: String,
    pub version: String,
    /// The index of its first row among the tab's rows after its fixed first one (the ragdoll
    /// row): the first mod's start at 0, a mod's after every section before it.
    pub first: usize,
    /// How many rows it holds.
    pub count: usize,
}

#[derive(Default)]
struct Registry {
    /// The rows in order.
    rows: Vec<&'static Spec>,
    /// Each distinct option (by key, kind and default) once, so a re-registration leaks nothing.
    interned: BTreeMap<String, &'static Spec>,
    /// The label texts by id offset, with the description each may carry.
    labels: Vec<(&'static str, Option<&'static str>)>,
    /// The entry label ids of each choice list.
    choices: Vec<&'static [u16]>,
    /// The sections, in load order.
    sections: Vec<SectionMeta>,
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
    reg.labels.push((leak(text), None));
    LABEL_BASE.saturating_add(u16::try_from(n).unwrap_or(0))
}

fn set_description(reg: &mut Registry, id: u16, text: &str) {
    if let Some(slot) = id
        .checked_sub(LABEL_BASE)
        .and_then(|n| reg.labels.get_mut(usize::from(n)))
    {
        *slot = (slot.0, Some(leak(text)));
    }
}

/// Register the active mods' sections (replaces the earlier registration).
pub fn set_sections(sections: &[SectionSpec]) {
    let _ = with(|reg| {
        let mut rows = Vec::new();
        let mut meta = Vec::new();
        for section in sections {
            let first = rows.len();
            for option in &section.options {
                if rows.len() >= MAX_ROWS {
                    break;
                }
                let index = u8::try_from(rows.len()).unwrap_or(0);
                let identity = format!(
                    "{}|{:?}|{}|{}",
                    option.key, option.kind, option.default, index
                );
                let spec = match reg.interned.get(&identity).copied() {
                    Some(spec) => spec,
                    None => {
                        let label = label_id(reg, &option.label);
                        if !option.description.is_empty() {
                            set_description(reg, label, &option.description);
                        }
                        let kind = match &option.kind {
                            RowKind::Bool => Kind::Check,
                            RowKind::Int { min, max } => Kind::Slider {
                                min: *min,
                                max: *max,
                            },
                            RowKind::Choice(names) => {
                                let ids: Vec<u16> =
                                    names.iter().map(|n| label_id(reg, n)).collect();
                                let slot = u16::try_from(reg.choices.len()).unwrap_or(0);
                                reg.choices.push(Box::leak(ids.into_boxed_slice()));
                                Kind::Choice(List::Mod(slot))
                            }
                        };
                        let spec: &'static Spec = Box::leak(Box::new(Spec {
                            mode: MODE,
                            row: FIRST_ROW.saturating_add(index),
                            section: "Mods",
                            key: leak(&option.key),
                            label,
                            tip: 0,
                            kind,
                            default: option.default,
                            honour: Honour::Now,
                        }));
                        reg.interned.insert(identity, spec);
                        spec
                    }
                };
                rows.push(spec);
            }
            meta.push(SectionMeta {
                id: section.id.clone(),
                name: section.name.clone(),
                version: section.version.clone(),
                first,
                count: rows.len() - first,
            });
        }
        reg.rows = rows;
        reg.sections = meta;
    });
}

/// The sections the tab lists: the active mods', in load order.
pub fn sections() -> Vec<SectionMeta> {
    with(|reg| reg.sections.clone()).unwrap_or_default()
}

/// The registered rows, in order.
pub fn rows() -> Vec<&'static Spec> {
    with(|reg| reg.rows.clone()).unwrap_or_default()
}

/// The text of a registered label id.
pub fn label_text(id: u16) -> Option<&'static str> {
    with(|reg| {
        let n = usize::from(id.checked_sub(LABEL_BASE)?);
        reg.labels.get(n).map(|(text, _)| *text)
    })
    .flatten()
}

/// The description of a mod option's label id (`None` when the mod gives none).
pub fn description(id: u16) -> Option<&'static str> {
    with(|reg| {
        let n = usize::from(id.checked_sub(LABEL_BASE)?);
        reg.labels.get(n).and_then(|(_, desc)| *desc)
    })
    .flatten()
}

/// The entry label ids of choice list `slot`.
pub fn choice_entries(slot: u16) -> &'static [u16] {
    with(|reg| reg.choices.get(usize::from(slot)).copied())
        .flatten()
        .unwrap_or(&[])
}
