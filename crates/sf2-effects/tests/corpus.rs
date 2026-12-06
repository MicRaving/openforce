// SPDX-License-Identifier: GPL-3.0-or-later
//! Corpus test: every effect XML of the three retail installs, when they are present.
//!
//! Without `SPELLFORCE2_INSTALL` (Gold) this test reports that it skipped; the Faith in Destiny
//! (`SPELLFORCE2_FID_INSTALL`) and Demons of the Past (`SPELLFORCE2_DOTP_INSTALL`) trees add their
//! own loose files when their variables are set. Nothing is written anywhere.
//!
//! The report is the acceptance evidence of `SF2\docs\spec\SF2-EFFECTS.md`:
//!
//! * per install: files, parsed, failed (grouped by reason with one example each);
//! * the inventory: elements per kind, tracks per type, dims, modes, statics, links and the
//!   attribute names each tag carries — with the names this crate does not read listed separately,
//!   which proves they are preserved rather than dropped;
//! * the totals against an independent count of the tags in the raw bytes, so nothing is counted
//!   twice or dropped;
//! * every track name the files write against [`sf2_effects::TRACK_TYPES`], and the one name the
//!   loader does not register;
//! * every reference an effect names, resolved against the whole install (PAK keys plus the loose
//!   add-on trees): first by path, then by base name — the engine finds a bare `resource` by
//!   searching, which is why `object_rock_grey_small05.drs` resolves out of `base/gfx/objects/`.
//!
//! Run with `cargo test -p sf2-effects --test corpus -- --nocapture` to see the report.

#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::indexing_slicing
)]

mod common;

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};

use common::{dotp_install, fid_install, install, mount, Tally};
use sf2_effects::{
    candidate_paths, references, Attrs, Dim, Effect, ElementKind, Mode, RefKind, Reference,
    KNOWN_EFFECT_ATTRS, KNOWN_ELEMENT_ATTRS, KNOWN_ENTRY_ATTRS, KNOWN_LINK_ATTRS,
    KNOWN_TRACK_ATTRS, TRACK_TYPES, UNREGISTERED_TRACK_NAMES,
};

/// The attribute names every `Static` carries.
const STATIC_ATTRS: &[&str] = &["type", "value"];

/// The element kinds every install writes (the corpus holds exactly these eight, `SF2-EFFECTS.md`).
const ELEMENT_KINDS: [&str; 8] = [
    "AnimatedMesh",
    "Billboard",
    "Decal",
    "Effect",
    "Emitter",
    "Light",
    "Mesh",
    "Satellite",
];

/// The registered track names no shipped effect file of an install writes (`SF2-FX-TRACK`).
const UNWRITTEN_TRACK_TYPES: [&str; 2] = ["Time", "Time Address"];

/// The references that no file of any of the three installs satisfies. Measured, not expected: they
/// are retail effects naming assets that were never shipped (four particle textures and one model).
/// `object_rock_grey_small05.drs` looks like a sixth but resolves by base name
/// (`base/gfx/objects/rock/green/`), so it is not listed here.
const RETAIL_GAPS: [(&str, &str); 5] = [
    ("texture", "./addon1/gfx/effects/dust01.dds"),
    ("texture", "./addon1/gfx/effects/dust02.dds"),
    ("texture", "./addon1/gfx/effects/streak01.dds"),
    ("texture", "./addon1/gfx/effects/streak03.dds"),
    ("model", "ME_DwarfLanternGlas.drs"),
];

/// Every file name of the three installs, normalised the way a PAK key is: lower case, backslashes.
#[derive(Default)]
struct Files {
    keys: BTreeSet<String>,
    by_basename: BTreeMap<String, Vec<String>>,
}

impl Files {
    fn add(&mut self, name: &str) {
        let key = name.to_ascii_lowercase().replace('/', "\\");
        if !self.keys.insert(key.clone()) {
            return;
        }
        if let Some(base) = key.rsplit('\\').next() {
            self.by_basename
                .entry(base.to_string())
                .or_default()
                .push(key);
        }
    }
}

/// How a reference was satisfied.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
enum Route {
    /// One of [`candidate_paths`] named the file.
    Path,
    /// The path forms missed and exactly one file in the installs has the base name.
    Basename,
}

/// What looking a reference up found.
enum Hit {
    /// The file, by one of the routes.
    Found(Route),
    /// Several files share the base name and no path form named one: not proof.
    Ambiguous,
    /// Nothing.
    None,
}

/// What the whole corpus says, accumulated over the installs.
#[derive(Default)]
struct Inventory {
    files: usize,
    parsed: usize,
    failed: Tally,
    effects: usize,
    unnamed_effects: usize,
    no_length: usize,
    elements: BTreeMap<String, usize>,
    nested_elements: usize,
    tracks: BTreeMap<String, usize>,
    /// `(track type, dim)` -> count, so the spec can state each type's own time base.
    track_dims: BTreeMap<(String, String), usize>,
    /// Track type -> `(scalar tracks, three-value tracks)`.
    track_shapes: BTreeMap<String, (usize, usize)>,
    dims: BTreeMap<String, usize>,
    modes: BTreeMap<String, usize>,
    statics: BTreeMap<String, usize>,
    attrs: BTreeMap<&'static str, BTreeMap<String, usize>>,
    links: usize,
    link_parents: BTreeMap<String, usize>,
    link_flags: BTreeMap<&'static str, usize>,
    entries: usize,
    scalar_entries: usize,
    vector_entries: usize,
    unsorted_tracks: usize,
    unknown_track_names: BTreeMap<String, usize>,
    unregistered_track_names: BTreeMap<String, usize>,
    unknown_dims: BTreeMap<String, usize>,
    unknown_modes: BTreeMap<String, usize>,
    refs: BTreeMap<RefKind, usize>,
    resolved: BTreeMap<(RefKind, Route), usize>,
    missing: BTreeMap<(RefKind, String), usize>,
    ambiguous: BTreeMap<String, usize>,
    embedded: usize,
    external_sub_effects: BTreeMap<String, usize>,
}

impl Inventory {
    fn add(&mut self, effect: &Effect, files: &Files) {
        self.effects += 1;
        if effect.name().is_none() {
            self.unnamed_effects += 1;
        }
        if effect.length().is_none() {
            self.no_length += 1;
        }
        self.count_attrs("Effect", &effect.attrs, KNOWN_EFFECT_ATTRS);
        for statik in &effect.statics {
            self.count_attrs("Static", &statik.attrs, STATIC_ATTRS);
            *self.statics.entry(statik.kind.clone()).or_default() += 1;
        }
        for track in &effect.tracks {
            self.add_track(track);
        }
        for element in effect.elements() {
            *self
                .elements
                .entry(element.kind.as_str().to_string())
                .or_default() += 1;
            if !element.elements.is_empty() {
                self.nested_elements += 1;
            }
            self.count_attrs("Element", &element.attrs, KNOWN_ELEMENT_ATTRS);
            for statik in &element.statics {
                self.count_attrs("Static", &statik.attrs, STATIC_ATTRS);
                *self.statics.entry(statik.kind.clone()).or_default() += 1;
            }
            for track in &element.tracks {
                self.add_track(track);
            }
            if let Some(link) = &element.link {
                self.links += 1;
                *self.link_parents.entry(link.parent.clone()).or_default() += 1;
                for (flag, set) in [
                    ("world", link.world),
                    ("floor", link.floor),
                    ("node", link.node),
                    ("aim", link.aim),
                    ("span", link.span),
                    ("impact", link.impact),
                ] {
                    if set {
                        *self.link_flags.entry(flag).or_default() += 1;
                    }
                }
                self.count_attrs("Link", &link.attrs, KNOWN_LINK_ATTRS);
            }
            if element.kind == ElementKind::Effect {
                if element.embedded() {
                    self.embedded += 1;
                } else if let Some(file) = element.file() {
                    *self
                        .external_sub_effects
                        .entry(file.to_string())
                        .or_default() += 1;
                }
            }
        }

        for reference in references(effect) {
            *self.refs.entry(reference.kind).or_default() += 1;
            match resolve(&reference, files) {
                Hit::Found(route) => {
                    *self.resolved.entry((reference.kind, route)).or_default() += 1;
                }
                Hit::Ambiguous => {
                    // Several files share the base name and no path named one: not proof of a
                    // resolution, so it is reported apart from the misses.
                    *self.ambiguous.entry(reference.name.clone()).or_default() += 1;
                }
                Hit::None => {
                    *self
                        .missing
                        .entry((reference.kind, reference.name.clone()))
                        .or_default() += 1;
                }
            }
        }
    }

    fn add_track(&mut self, track: &sf2_effects::Track) {
        *self.tracks.entry(track.kind_name.clone()).or_default() += 1;
        *self
            .track_dims
            .entry((track.kind_name.clone(), track.dim.as_str().to_string()))
            .or_default() += 1;
        let shape = self
            .track_shapes
            .entry(track.kind_name.clone())
            .or_default();
        if track.entries.iter().any(|entry| entry.values.is_some()) {
            shape.1 += 1;
        } else {
            shape.0 += 1;
        }
        *self.dims.entry(track.dim.as_str().to_string()).or_default() += 1;
        *self
            .modes
            .entry(track.mode.as_str().to_string())
            .or_default() += 1;
        if matches!(track.dim, Dim::Unknown(_)) {
            *self
                .unknown_dims
                .entry(track.dim.as_str().to_string())
                .or_default() += 1;
        }
        if matches!(track.mode, Mode::Unknown(_)) {
            *self
                .unknown_modes
                .entry(track.mode.as_str().to_string())
                .or_default() += 1;
        }
        if !TRACK_TYPES.contains(&track.kind_name.as_str()) {
            let known = UNREGISTERED_TRACK_NAMES.contains(&track.kind_name.as_str());
            let into = if known {
                &mut self.unregistered_track_names
            } else {
                &mut self.unknown_track_names
            };
            *into.entry(track.kind_name.clone()).or_default() += 1;
        }
        if track
            .entries
            .windows(2)
            .any(|pair| pair[0].index > pair[1].index)
        {
            self.unsorted_tracks += 1;
        }
        self.count_attrs("Track", &track.attrs, KNOWN_TRACK_ATTRS);
        for entry in &track.entries {
            self.entries += 1;
            if entry.values.is_some() {
                self.vector_entries += 1;
            } else {
                self.scalar_entries += 1;
            }
            self.count_attrs("Entry", &entry.attrs, KNOWN_ENTRY_ATTRS);
        }
    }

    fn count_attrs(&mut self, tag: &'static str, attrs: &Attrs, known: &[&str]) {
        let entry = self.attrs.entry(tag).or_default();
        for (name, _) in attrs.pairs() {
            *entry.entry(name.clone()).or_default() += 1;
        }
        for (name, _) in attrs.unknown(known) {
            *entry.entry(format!("UNREAD {name}")).or_default() += 1;
        }
    }

    /// The registered track names this inventory's files never write, in table order.
    fn unused_track_types(&self) -> Vec<&'static str> {
        TRACK_TYPES
            .iter()
            .copied()
            .filter(|name| !self.tracks.contains_key(*name))
            .collect()
    }

    fn report(&self, label: &str) {
        println!(
            "\n{label}: {} files, {} parsed, {} failed",
            self.files,
            self.parsed,
            self.files - self.parsed
        );
        for (reason, count) in &self.failed.failed {
            println!("   failed {count:>5}  {reason}");
        }
        for example in &self.failed.examples {
            println!("      e.g. {example}");
        }
        println!(
            "   effect roots: {} without a name, {} without a length",
            self.unnamed_effects, self.no_length
        );
        println!(
            "   elements: {} total, {} carry a child element, {} links",
            self.elements.values().sum::<usize>(),
            self.nested_elements,
            self.links
        );
        for (kind, count) in &self.elements {
            println!("      {count:>6}  {kind}");
        }
        println!(
            "   tracks: {} total over {} types; keys {} ({} scalar, {} three-value), {} out of order",
            self.tracks.values().sum::<usize>(),
            self.tracks.len(),
            self.entries,
            self.scalar_entries,
            self.vector_entries,
            self.unsorted_tracks
        );
        for (kind, count) in &self.tracks {
            println!("      {count:>6}  {kind:?}");
        }
        let unused = self.unused_track_types();
        println!(
            "   loader track vocabulary: {} of {} names written, {} never written: {unused:?}",
            TRACK_TYPES.len() - unused.len(),
            TRACK_TYPES.len(),
            unused.len()
        );
        println!(
            "   unregistered XML track names (kept verbatim, counted, not dropped): {:?}",
            self.unregistered_track_names
        );
        println!("   per track type (count: dims, shape):");
        for (kind, count) in &self.tracks {
            let dims: Vec<String> = self
                .track_dims
                .iter()
                .filter(|((name, _), _)| name == kind)
                .map(|((_, dim), uses)| format!("{dim} {uses}"))
                .collect();
            let (scalar, vector) = self.track_shapes.get(kind).copied().unwrap_or((0, 0));
            println!(
                "      {count:>6}  {kind:?}: {}, {scalar} scalar / {vector} vector",
                dims.join(", ")
            );
        }
        println!("   dims:");

        for (dim, count) in &self.dims {
            println!("      {count:>6}  {dim}");
        }
        println!("   modes:");
        for (mode, count) in &self.modes {
            println!("      {count:>6}  {mode}");
        }
        println!("   link parents:");
        for (parent, count) in &self.link_parents {
            println!("      {count:>6}  {parent:?}");
        }
        println!("   link flags set:");
        for (flag, count) in &self.link_flags {
            println!("      {count:>6}  {flag}");
        }
        println!("   statics:");
        for (kind, count) in &self.statics {
            println!("      {count:>6}  {kind}");
        }
        println!("   embedded sub-effects: {}", self.embedded);
        for (file, count) in &self.external_sub_effects {
            println!("   external sub-effect {count:>4}  {file}");
        }
        println!("   attributes per tag:");
        for (tag, names) in &self.attrs {
            println!(
                "      <{tag}>: {}",
                names.keys().cloned().collect::<Vec<_>>().join(", ")
            );
        }
        println!(
            "   references: {} ({} resolved, {} missing) by",
            self.refs.values().sum::<usize>(),
            self.resolved.values().sum::<usize>(),
            self.missing.values().sum::<usize>()
        );
        for (kind, count) in &self.refs {
            let by_path = self
                .resolved
                .get(&(*kind, Route::Path))
                .copied()
                .unwrap_or(0);
            let by_name = self
                .resolved
                .get(&(*kind, Route::Basename))
                .copied()
                .unwrap_or(0);
            println!(
                "      {:<10} {count:>6} named, {:>6} by path, {:>4} by base name",
                kind.as_str(),
                by_path,
                by_name
            );
        }
        if !self.ambiguous.is_empty() {
            let names = self.ambiguous.values().sum::<usize>();
            println!("   references left open by an ambiguous base name: {names}");
            for (name, count) in self.ambiguous.iter().take(8) {
                println!("      {count:>4}  {name}");
            }
        }
        if !self.missing.is_empty() {
            println!("   missing references:");
            for ((kind, name), count) in &self.missing {
                println!("      {count:>4}  {:<10} {name}", kind.as_str());
            }
        }
        if !self.unknown_track_names.is_empty() {
            println!("   track names the loader does not register:");
            for (name, count) in &self.unknown_track_names {
                println!("      {count:>6}  {name:?}");
            }
        }
    }
}

/// The file a reference names, by one of the two routes.
fn resolve(reference: &Reference, files: &Files) -> Hit {
    for candidate in candidate_paths(reference) {
        let key = candidate.to_ascii_lowercase().replace('/', "\\");
        if files.keys.contains(&key) {
            return Hit::Found(Route::Path);
        }
    }
    // The engine finds a bare `resource` by searching the install, not by a path the file spells.
    let base = reference
        .name
        .rsplit(['/', '\\'])
        .next()
        .unwrap_or(&reference.name)
        .to_ascii_lowercase();
    match files.by_basename.get(&base).map(Vec::len) {
        Some(1) => Hit::Found(Route::Basename),
        Some(_) => Hit::Ambiguous,
        None => Hit::None,
    }
}

/// Every `.xml` under `root` whose relative path contains `gfx/effects`.
fn effect_files(root: &Path) -> Vec<(PathBuf, String)> {
    let mut out: Vec<(PathBuf, String)> = common::files_with(root, "xml")
        .into_iter()
        .filter(|(_, relative)| {
            relative
                .to_ascii_lowercase()
                .replace('/', "\\")
                .contains("gfx\\effects")
        })
        .collect();
    out.sort();
    out
}

#[test]
#[ignore = "heavy: every effect XML of the three installs (2,758 files) and every reference resolved, \
           about 50 s here and 46 s on the SF2 lane"]
fn every_effect_parses_and_every_reference_resolves() {
    let Some(gold) = install() else {
        println!("SPELLFORCE2_INSTALL is not set: effect corpus test skipped");
        return;
    };
    let mount = mount(&gold);

    // One name space for the three installs: the Gold PAK keys plus every loose add-on file.
    let mut files = Files::default();
    for key in mount.keys() {
        files.add(key);
    }
    let mut add_on_trees: Vec<(&str, PathBuf)> = Vec::new();
    for (label, root) in [
        ("faith in destiny", fid_install()),
        ("demons of the past", dotp_install()),
    ] {
        let Some(root) = root else {
            println!("{label}: its install variable is not set, skipped");
            continue;
        };
        for (_, relative) in common::files_with(&root, "xml") {
            // Only the loose trees' file names matter here; the XML list is walked again below.
            files.add(&relative);
        }
        for (_, relative) in common::files_with(&root, "dds") {
            files.add(&relative);
        }
        for (_, relative) in common::files_with(&root, "drs") {
            files.add(&relative);
        }
        for (_, relative) in common::files_with(&root, "ska") {
            files.add(&relative);
        }
        add_on_trees.push((label, root));
    }

    let mut inventory = Inventory::default();
    let mut text_nodes = 0usize;
    let mut unknown_tags: BTreeMap<String, usize> = BTreeMap::new();
    let mut censused = 0usize;

    let keys: Vec<String> = mount
        .keys()
        .into_iter()
        .filter(|key| key.to_ascii_lowercase().ends_with(".xml"))
        .filter(|key| key.to_ascii_lowercase().contains("gfx\\effects"))
        .map(str::to_string)
        .collect();
    for key in &keys {
        inventory.files += 1;
        let Ok(bytes) = mount.read(key) else {
            inventory.failed.fail("read error".to_string(), key.clone());
            continue;
        };
        censused += 1;
        match sf2_effects::parse(&bytes, Some(key.clone())) {
            Ok(effect) => {
                inventory.parsed += 1;
                inventory.add(&effect, &files);
                census(&bytes, &mut unknown_tags, &mut text_nodes);
            }
            Err(error) => inventory.failed.fail(error.to_string(), key.clone()),
        }
    }

    inventory.report("gold");
    assert_vocabulary(&inventory, "gold");

    // The two add-on trees are loose files, not PAKs.
    for (label, root) in &add_on_trees {
        let mut local = Inventory::default();
        for (path, relative) in effect_files(root) {
            local.files += 1;
            let Ok(bytes) = std::fs::read(&path) else {
                local
                    .failed
                    .fail("read error".to_string(), relative.clone());
                continue;
            };
            censused += 1;
            census(&bytes, &mut unknown_tags, &mut text_nodes);
            match sf2_effects::parse(&bytes, Some(relative.clone())) {
                Ok(effect) => {
                    local.parsed += 1;
                    local.add(&effect, &files);
                }
                Err(error) => local.failed.fail(error.to_string(), relative.clone()),
            }
        }
        local.report(label);
        assert_eq!(
            local.parsed,
            local.files,
            "{label}: {} of {} effect files did not parse",
            local.files - local.parsed,
            local.files
        );
        assert_vocabulary(&local, label);
        for (key, count) in local.missing {
            *inventory.missing.entry(key).or_default() += count;
        }
        for (name, count) in local.unregistered_track_names {
            *inventory.unregistered_track_names.entry(name).or_default() += count;
        }
        for (name, count) in local.unknown_track_names {
            *inventory.unknown_track_names.entry(name).or_default() += count;
        }
    }

    println!("\n   census: {censused} files, {text_nodes} with a text node");
    if !unknown_tags.is_empty() {
        println!("   tags this crate does not model:");
        for (tag, count) in &unknown_tags {
            println!("      {count:>6}  <{tag}>");
        }
    }

    assert_eq!(inventory.files, 740, "the Gold install's effect XML count");
    assert_eq!(
        inventory.parsed,
        inventory.files,
        "{} of {} effect files did not parse",
        inventory.files - inventory.parsed,
        inventory.files
    );
    // Against an independent count of the tags in the raw bytes of the same 740 files, so nothing
    // is counted twice and nothing is dropped.
    assert_eq!(inventory.elements.values().sum::<usize>(), 2675, "elements");
    assert_eq!(inventory.tracks.values().sum::<usize>(), 82_698, "tracks");
    assert_eq!(inventory.entries, 89_924, "keys");
    assert_eq!(inventory.statics.values().sum::<usize>(), 5_510, "statics");
    assert_eq!(inventory.links, 2675, "every element carries a link");
    assert!(
        inventory.unknown_track_names.is_empty(),
        "track names outside TRACK_TYPES: {:?}",
        inventory.unknown_track_names
    );
    assert!(
        inventory.unregistered_track_names == BTreeMap::from([("Texture Division".to_string(), 6)]),
        "unregistered track names: {:?}",
        inventory.unregistered_track_names
    );
    assert!(
        inventory.unknown_dims.is_empty() && inventory.unknown_modes.is_empty(),
        "dims {:?} modes {:?}",
        inventory.unknown_dims,
        inventory.unknown_modes
    );
    assert!(unknown_tags.is_empty(), "unmodelled tags: {unknown_tags:?}");
    // Every attribute a file writes is one this crate names; anything else would show up here as
    // `UNREAD <name>` and prove the reader dropped something a mod could add.
    assert!(
        !inventory
            .attrs
            .values()
            .any(|names| names.keys().any(|name| name.starts_with("UNREAD"))),
        "unread attributes: {:?}",
        inventory.attrs
    );
    assert_eq!(text_nodes, 0, "effect XML carries no text nodes");
    assert!(
        inventory.ambiguous.is_empty(),
        "base names more than one file shares: {:?}",
        inventory.ambiguous
    );
    // The only references no install satisfies are retail's own gaps.
    let gaps: BTreeSet<(&str, &str)> = RETAIL_GAPS.into_iter().collect();
    for (kind, name) in inventory.missing.keys() {
        assert!(
            gaps.contains(&(kind.as_str(), name.as_str())),
            "unexpected unresolvable reference: {} {name}",
            kind.as_str()
        );
    }
    // The element kinds the corpus holds; a new one is a spec change, not a silent addition.
    assert_eq!(
        inventory.elements.keys().cloned().collect::<BTreeSet<_>>(),
        ELEMENT_KINDS
            .iter()
            .map(|kind| (*kind).to_string())
            .collect::<BTreeSet<_>>()
    );
}

/// The track and element vocabulary of one install (`SF2-EFFECTS.md`, SF2-FX-TRACK): 62 of the 64
/// registered track names written, the one unregistered name on two tracks, and the eight element
/// kinds. A name that leaves this shape is a deliberate spec change, not a silent addition.
fn assert_vocabulary(inventory: &Inventory, label: &str) {
    assert_eq!(
        inventory.unused_track_types(),
        UNWRITTEN_TRACK_TYPES,
        "{label}: registered track names no effect file writes"
    );
    assert_eq!(
        inventory.unregistered_track_names,
        BTreeMap::from([("Texture Division".to_string(), 2)]),
        "{label}: track names the loader lacks"
    );
    assert!(
        inventory.unknown_track_names.is_empty(),
        "{label}: track names outside TRACK_TYPES and UNREGISTERED_TRACK_NAMES: {:?}",
        inventory.unknown_track_names
    );
    assert_eq!(
        inventory.elements.keys().cloned().collect::<BTreeSet<_>>(),
        ELEMENT_KINDS
            .iter()
            .map(|kind| (*kind).to_string())
            .collect::<BTreeSet<_>>(),
        "{label}: element types"
    );
    assert!(
        inventory.unknown_dims.is_empty() && inventory.unknown_modes.is_empty(),
        "{label}: dims {:?} modes {:?}",
        inventory.unknown_dims,
        inventory.unknown_modes
    );
}

/// Count the tags this crate does not model and the files that carry a text node.
fn census(bytes: &[u8], unknown_tags: &mut BTreeMap<String, usize>, text_nodes: &mut usize) {
    for tag in tag_census(bytes) {
        if !matches!(
            tag.as_str(),
            "Effect" | "Element" | "Track" | "Entry" | "Static" | "Link"
        ) {
            *unknown_tags.entry(tag).or_default() += 1;
        }
    }
    if has_text_node(bytes) {
        *text_nodes += 1;
    }
}

/// The tag names a file writes, in order.
fn tag_census(bytes: &[u8]) -> Vec<String> {
    let mut reader = quick_xml::Reader::from_reader(bytes);
    let mut buffer = Vec::new();
    let mut out = Vec::new();
    loop {
        match reader.read_event_into(&mut buffer) {
            Ok(quick_xml::events::Event::Start(start))
            | Ok(quick_xml::events::Event::Empty(start)) => {
                out.push(String::from_utf8_lossy(start.name().as_ref()).to_string());
            }
            Ok(quick_xml::events::Event::Eof) | Err(_) => break,
            _ => {}
        }
        buffer.clear();
    }
    out
}

/// Whether any element has text between its tags (the corpus has none).
fn has_text_node(bytes: &[u8]) -> bool {
    let mut reader = quick_xml::Reader::from_reader(bytes);
    let mut buffer = Vec::new();
    loop {
        match reader.read_event_into(&mut buffer) {
            Ok(quick_xml::events::Event::Text(text)) => {
                let decoded = text.decode().unwrap_or_default();
                if !decoded.trim().is_empty() {
                    return true;
                }
            }
            Ok(quick_xml::events::Event::Eof) | Err(_) => break,
            _ => {}
        }
        buffer.clear();
    }
    false
}
