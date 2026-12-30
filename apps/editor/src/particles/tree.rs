// SPDX-License-Identifier: GPL-3.0-or-later
//! The particle editor's tree: the effect's objects, their movies, tracks and elements.
//!
//! One row per object, and under it the object's movie (its particle count), the movie's tracks
//! and the object's elements; a sub-object opens its own rows. A click selects a row and the
//! parameter panel ([`super::params`]) shows what it holds. The tree is read-only: adding,
//! removing and changing happen in the parameter panel, so a row never grows a button that the
//! same value has twice.

use egui::{RichText, Ui};
use sf_render::effects::library::Element;
use sf_render::effects::movie::{TrackId, TrackKind};

use super::doc::{FxDoc, Role};
use super::graph;
use crate::ui::icons::Icon;
use crate::ui::widgets::{self, ListRow};
use sf_render::effects::ObjectId;

/// What the parameter panel edits.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Selection {
    /// An effect object: its restriction, radius, bone and the elements it holds.
    Object(ObjectId),
    /// One element of an object.
    Element(ObjectId, usize),
    /// One track of an object's movie.
    Track(ObjectId, Role, TrackId),
    /// An object's movie: the particle count and where its tracks are added.
    Movie(ObjectId),
}

impl Default for Selection {
    fn default() -> Self {
        Selection::Object(0)
    }
}

/// Whether `selection` still names something in `doc`; a removed row falls back to the root.
pub fn keep_valid(doc: &FxDoc, selection: &mut Selection) {
    let object_ok = |id: ObjectId| doc.object(id).is_some();
    let valid = match *selection {
        Selection::Object(id) => object_ok(id),
        Selection::Movie(id) => doc.movie_of(id).is_some(),
        Selection::Element(id, index) => doc
            .object(id)
            .is_some_and(|object| index < object.elements.len()),
        Selection::Track(id, _, track) => doc.track(track).is_some() && object_ok(id),
    };
    if !valid {
        *selection = Selection::Object(doc.root);
    }
}

/// Draw the tree; returns whether the selection changed.
pub fn tree(ui: &mut Ui, doc: &FxDoc, selection: &mut Selection) -> bool {
    let before = *selection;
    egui::ScrollArea::vertical()
        .id_salt("particle-tree")
        .auto_shrink([false, false])
        .show(ui, |ui| {
            object_rows(ui, doc, doc.root, selection, 0);
        });
    *selection != before
}

fn object_rows(
    ui: &mut Ui,
    doc: &FxDoc,
    id: ObjectId,
    selection: &mut Selection,
    depth: usize,
) -> bool {
    let Some(object) = doc.object(id) else {
        return false;
    };
    let mut changed = false;
    let title = if id == doc.root {
        "The effect".to_string()
    } else {
        format!("Sub-object {id}")
    };
    let subtitle = format!(
        "{}, radius {:.2}, {} element{}",
        restriction_words(object.restriction),
        object.radius,
        object.elements.len(),
        crate::ui::widgets::plural_suffix(object.elements.len())
    );
    if row(
        ui,
        0.0,
        ("fx-object", id),
        ListRow {
            icon: Some(Icon::Sparkles),
            subtitle: Some(&subtitle),
            selected: matches!(selection, Selection::Object(selected) if *selected == id),
            ..ListRow::new(&title)
        },
    ) {
        *selection = Selection::Object(id);
        changed = true;
    }

    if let Some(movie) = doc.movie_of(id) {
        let tracks = doc.tracks_of(id).len();
        let label = format!("Particles: {}", movie.particles);
        let count = format!(
            "{tracks} track{}",
            crate::ui::widgets::plural_suffix(tracks)
        );
        if row(
            ui,
            INDENT,
            ("fx-movie", id),
            ListRow {
                badge: Some((&count, widgets::BadgeTone::Neutral)),
                selected: matches!(selection, Selection::Movie(selected) if *selected == id),
                ..ListRow::new(&label)
            },
        ) {
            *selection = Selection::Movie(id);
            changed = true;
        }
        for (role, track) in doc.tracks_of(id) {
            let Some(entry) = doc.track(track) else {
                continue;
            };
            let title = format!("{}: {}", role.label(), kind_words(&entry.kind));
            let when = format!(
                "{:.2}\u{2013}{:.2} s, {}",
                entry.timing.start,
                entry.timing.end,
                graph::play_label(entry.timing.play)
            );
            if row(
                ui,
                2.0 * INDENT,
                ("fx-track", id, role.label(), track),
                ListRow {
                    subtitle: Some(&when),
                    selected: matches!(selection,
                        Selection::Track(selected, selected_role, selected_track)
                            if *selected == id && *selected_role == role
                                && *selected_track == track),
                    ..ListRow::new(&title)
                },
            ) {
                *selection = Selection::Track(id, role, track);
                changed = true;
            }
        }
    } else {
        ui.horizontal(|ui| {
            ui.add_space(INDENT);
            ui.label(RichText::new("No particles of its own").small().weak());
        });
    }

    for (index, element) in object.elements.iter().enumerate() {
        let label = element_words(element);
        if row(
            ui,
            INDENT,
            ("fx-element", id, index),
            ListRow {
                selected: matches!(selection, Selection::Element(selected, selected_index)
                    if *selected == id && *selected_index == index),
                ..ListRow::new(&label)
            },
        ) {
            *selection = Selection::Element(id, index);
            changed = true;
        }
    }
    // Sub-objects below the elements that name them.
    for element in &object.elements {
        if let Element::Sub(sub) = element {
            if depth < 6 {
                ui.horizontal(|ui| ui.add_space(12.0));
                changed |= object_rows(ui, doc, *sub, selection, depth + 1);
            }
        }
    }
    changed
}

/// One level of the tree's indent.
const INDENT: f32 = 12.0;

/// One tree row of the kit, `indent` points in. A cut title or subtitle is read whole on hover.
/// Returns whether it was clicked.
fn row(
    ui: &mut Ui,
    indent: f32,
    id: impl std::hash::Hash + std::fmt::Debug,
    content: ListRow<'_>,
) -> bool {
    let tip = match content.subtitle {
        Some(subtitle) => format!("{}\n{subtitle}", content.title),
        None => content.title.to_string(),
    };
    let content = ListRow {
        tooltip: Some(&tip),
        ..content
    };
    ui.horizontal(|ui| {
        ui.spacing_mut().item_spacing.x = 0.0;
        ui.add_space(indent);
        widgets::list_row(ui, egui::Id::unique(id), content).clicked()
    })
    .inner
}

/// The words an element is listed by.
pub fn element_words(element: &Element) -> String {
    match element {
        Element::Billboard(mesh) => format!("Billboard {mesh}"),
        Element::Decal(mesh) => format!("Decal {mesh}"),
        Element::Mesh(mesh) => format!("Mesh {mesh}"),
        Element::Skin(mesh) => format!("Animated skin {mesh}"),
        Element::Light(light) => {
            format!("Light, reach {:.1}–{:.1}", light.near, light.far)
        }
        Element::Sub(id) => format!("Sub-object {id}"),
    }
}

/// The words a track's kind is listed by.
pub fn kind_words(kind: &TrackKind) -> &'static str {
    match kind {
        TrackKind::Rotation { .. } => "rotation",
        TrackKind::Translation { .. } => "translation",
        TrackKind::Scale { .. } => "scale",
        TrackKind::Colour { .. } => "colour",
        TrackKind::Float { .. } => "value",
        TrackKind::Table { .. } => "path table",
        TrackKind::Choose => "element picker",
        TrackKind::Sound { .. } => "sound",
        TrackKind::Other => "sound or animation",
    }
}

/// The restriction bits in words (`kDrwCs*`).
pub fn restriction_words(bits: u32) -> String {
    use sf_render::effects::library::restriction as r;
    let names = [
        (r::WORLD, "to the world"),
        (r::BONE, "to a bone"),
        (r::FLOOR, "on the ground"),
        (r::OBJECT, "in the object's frame"),
        (r::RESET_ROTATION, "without the parent's turn"),
        (r::AIM, "aimed at the target"),
        (r::PROJECTILE, "flown to the target"),
        (r::SPAN, "along the flight"),
        (r::SWAP, "swapped ends"),
        (r::TINT_TARGET, "tinting the target"),
    ];
    let listed: Vec<&str> = names
        .iter()
        .filter(|(bit, _)| bits & bit != 0)
        .map(|(_, words)| *words)
        .collect();
    if listed.is_empty() {
        "in the parent's frame".to_string()
    } else {
        listed.join(", ")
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
    use sf_render::effects::library::LightElement;

    fn draw(doc: &FxDoc, selection: &mut Selection) -> egui::FullOutput {
        let ctx = egui::Context::default();
        let mut output = ctx.run_pass(egui::RawInput::default(), |ctx| {
            ctx.root_ui(|ui| tree(ui, doc, selection));
        });
        output.textures_delta.clear();
        output
    }

    #[test]
    fn the_tree_draws_a_scratch_effect() {
        let doc = FxDoc::scratch("Ember", Some("effect_spell_flare"));
        let mut selection = Selection::default();
        let output = draw(&doc, &mut selection);
        assert!(!output.shapes.is_empty());
        assert_eq!(selection, Selection::Object(0));
    }

    #[test]
    fn every_kind_of_row_is_drawn_for_a_full_tree() {
        let mut doc = FxDoc::scratch("Full", Some("flare"));
        doc.add_element(0, Element::Light(LightElement::default()));
        doc.add_element(0, Element::Decal("pool".into()));
        doc.add_element(0, Element::Mesh("dust".into()));
        doc.add_element(0, Element::Skin("banner".into()));
        let child = doc.new_sub_object();
        doc.add_element(0, Element::Sub(child));
        doc.add_track(0, Role::Choose, TrackKind::Choose);
        doc.add_track(0, Role::Numbers, TrackKind::Float { from: 0.0, to: 1.0 });
        let mut selection = Selection::default();
        let output = draw(&doc, &mut selection);
        assert!(!output.shapes.is_empty());
        for element in &doc.objects[0].elements {
            assert!(!element_words(element).is_empty());
        }
    }

    #[test]
    fn a_removed_row_falls_back_to_the_root() {
        let mut doc = FxDoc::scratch("Ember", Some("flare"));
        let mut selection = Selection::Element(0, 0);
        keep_valid(&doc, &mut selection);
        assert_eq!(
            selection,
            Selection::Element(0, 0),
            "the billboard is there"
        );
        doc.remove_element(0, 0);
        keep_valid(&doc, &mut selection);
        assert_eq!(selection, Selection::Object(0));
        let mut track_selection = Selection::Track(0, Role::Transform, 99);
        keep_valid(&doc, &mut track_selection);
        assert_eq!(track_selection, Selection::Object(0));
    }

    #[test]
    fn words_stay_words() {
        assert_eq!(restriction_words(0), "in the parent's frame");
        assert!(restriction_words(1).contains("world"));
        assert_eq!(kind_words(&TrackKind::Choose), "element picker");
        assert!(element_words(&Element::Sub(3)).contains("3"));
    }
}
