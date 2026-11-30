// SPDX-License-Identifier: GPL-3.0-or-later
//! The selected row's parameters: the object, its movie, one track or one element.
//!
//! Every value is shown in the engine's units and in words: a radius and a translation in world
//! units, a range in seconds, a scale as a factor, a colour `0..=1`, a bone by its name, a
//! restriction by what it follows, a rotation in degrees about an axis. Nothing here repeats a
//! value the tree already shows (the tree lists a track's kind and range; this panel edits them).
//!
//! A change is reported as `true` and marks the document dirty; the panel never writes a file.

use egui::{RichText, Ui};
use sf_render::effects::library::{restriction, Element, LightElement};
use sf_render::effects::movie::{axis_angle, Dim, Play, Shape, Spin, TrackKind, Trail};
use sf_render::effects::ObjectId;

use crate::ui::icons::Icon;
use crate::ui::style;
use crate::ui::widgets::{self, ButtonKind, PropertyField, PropertyState};

use super::doc::{FxDoc, Role};
use super::graph;
use super::lua;
use super::tree::{self, Selection};

/// The six axes a rotation may be edited about, with their words.
const AXES: [([f32; 3], &str); 6] = [
    ([0.0, 0.0, 1.0], "the vertical (z)"),
    ([0.0, 0.0, -1.0], "the vertical, the other way (-z)"),
    ([1.0, 0.0, 0.0], "east–west (x)"),
    ([-1.0, 0.0, 0.0], "east–west, the other way (-x)"),
    ([0.0, 1.0, 0.0], "north–south (y)"),
    ([0.0, -1.0, 0.0], "north–south, the other way (-y)"),
];

/// The restriction bits, each with the words the panel uses and what the engine does with it.
const RESTRICTIONS: [(u32, &str, &str); 9] = [
    (
        restriction::WORLD,
        "Follows the world's axes",
        "kDrwCsWorld: the object keeps the world's turn instead of its parent's",
    ),
    (
        restriction::FLOOR,
        "Stays on the ground",
        "kDrwCsFloor: the object's height is the ground under it",
    ),
    (
        restriction::OBJECT,
        "Turned by its object",
        "kDrwCsObject: the object keeps the target object's turn",
    ),
    (
        restriction::RESET_ROTATION,
        "Without its parent's turn",
        "kDrwCsResetRotation: the parent's rotation is taken out, its size stays",
    ),
    (
        restriction::AIM,
        "Aimed at the target",
        "kDrwCsAim: the object turns towards the target",
    ),
    (
        restriction::PROJECTILE,
        "Flown from the caster to the target",
        "kDrwCsProjectile: the frame is carried along the flight",
    ),
    (
        restriction::SPAN,
        "Stretched along the flight",
        "kDrwCsSpan: the object spans the source to the target",
    ),
    (
        restriction::SWAP,
        "With its ends swapped",
        "kDrwCsSwap: the flight's source and target swap",
    ),
    (
        restriction::TINT_TARGET,
        "Tints the target figure",
        "kDrwCsTintTarget: the movie's target colour is the figure's tint",
    ),
];

/// The panel's transient choices (the mesh search a texture picker filters by).
#[derive(Clone, Debug, Default)]
pub struct ParamsState {
    /// The text the mesh list is filtered by.
    pub mesh_search: String,
}

/// One field row of the kit: the label column, then `add`'s widget filling the value column.
fn field<R: Default>(ui: &mut Ui, label: &str, add: impl FnOnce(&mut Ui) -> R) -> R {
    widgets::property_row(
        ui,
        label,
        &PropertyState::new("", None),
        PropertyField::Widget,
        None,
        label,
        add,
    )
    .value
}

/// A field row holding a slider: the kit's row makes every control as wide as the value column,
/// so the slider's own number box is given its narrow width back and the rail takes the rest.
fn slider_field(ui: &mut Ui, label: &str, add: impl FnOnce(&mut Ui) -> bool) -> bool {
    field(ui, label, |ui| {
        let width = ui.available_width();
        ui.spacing_mut().interact_size.x = SLIDER_NUMBER;
        ui.spacing_mut().slider_width = (width - SLIDER_NUMBER - 24.0).max(40.0);
        add(ui)
    })
}

/// The width of a slider's number box.
const SLIDER_NUMBER: f32 = 64.0;

/// The width of each number box of a keyframe row.
const KEYFRAME_NUMBER: f32 = 52.0;

/// A combo box that fills a field row's value column and cuts a longer choice short.
fn field_combo(
    ui: &mut Ui,
    id: impl std::hash::Hash + std::fmt::Debug,
    selected: &str,
    items: impl FnOnce(&mut Ui),
) {
    egui::ComboBox::from_id_salt(id)
        .selected_text(selected)
        .width(ui.available_width())
        .truncate()
        .show_ui(ui, items)
        .response
        .on_hover_text(selected);
}

/// The kit's switch with its words; a click on either flips it. Returns whether it changed.
fn switch(ui: &mut Ui, value: &mut bool, words: &str, hint: &str) -> bool {
    ui.horizontal(|ui| {
        let before = *value;
        widgets::toggle(ui, value, hint);
        let label = ui.add(egui::Label::new(words).sense(egui::Sense::click()));
        if label.on_hover_text(hint).clicked() {
            *value = !*value;
        }
        *value != before
    })
    .inner
}

/// The kit's button in its everyday role.
fn action(ui: &mut Ui, label: &str, hint: &str) -> egui::Response {
    widgets::button(ui, ButtonKind::Default, None, label, true, hint)
}

/// A removal: the kit's danger button.
fn danger(ui: &mut Ui, label: &str, hint: &str) -> egui::Response {
    widgets::button(ui, ButtonKind::Danger, Some(Icon::Trash), label, true, hint)
}

/// The heading of the selected row: its name, and what it is in a few words under it.
fn heading(ui: &mut Ui, title: &str, words: Option<&str>) {
    style::slot_title(ui, title);
    if let Some(words) = words {
        ui.label(
            RichText::new(words)
                .small()
                .color(style::theme(ui.ctx()).mute),
        );
    }
    ui.separator();
}

/// The selected row's parameters. Returns whether an edit was made.
#[allow(clippy::too_many_arguments)]
pub fn params(
    ui: &mut Ui,
    doc: &mut FxDoc,
    selection: &mut Selection,
    catalog: &[String],
    state: &mut ParamsState,
    has_mesh: &dyn Fn(&str) -> bool,
) -> bool {
    let mut edited = false;
    match *selection {
        Selection::Object(id) => {
            edited |= object_params(ui, doc, selection, id, catalog);
        }
        Selection::Movie(id) => edited |= movie_params(ui, doc, selection, id),
        Selection::Track(id, role, track) => {
            edited |= track_params(ui, doc, selection, id, role, track);
        }
        Selection::Element(id, index) => {
            edited |= element_params(ui, doc, selection, id, index, catalog, state, has_mesh);
        }
    }
    edited
}

fn object_params(
    ui: &mut Ui,
    doc: &mut FxDoc,
    selection: &mut Selection,
    id: ObjectId,
    catalog: &[String],
) -> bool {
    let mut edited = false;
    let title = if id == doc.root {
        "The effect".to_string()
    } else {
        format!("Sub-object {id}")
    };
    let words = tree::restriction_words(doc.object(id).map_or(0, |object| object.restriction));
    heading(ui, &title, Some(&words));
    let mut radius = doc.object(id).map_or(1.5, |object| object.radius);
    if slider_field(ui, "Bounding radius", |ui| {
        ui.add(
            egui::Slider::new(&mut radius, 0.1..=50.0)
                .suffix(" units")
                .fixed_decimals(2),
        )
        .on_hover_text("the reach the engine uses for the effect's bounding sphere")
        .changed()
    }) {
        if let Some(object) = doc.object_mut(id) {
            object.radius = radius;
        }
        edited = true;
    }
    // The bone and where a flight starts from.
    if bone_combo(ui, "Bone it hangs on", doc, id, false) {
        edited = true;
    }
    if bone_combo(ui, "Flight starts at", doc, id, true) {
        edited = true;
    }
    ui.add_space(4.0);
    ui.label(RichText::new("Follows").strong());
    let bits = doc.object(id).map_or(0, |object| object.restriction);
    for (bit, words, hint) in RESTRICTIONS {
        let mut on = bits & bit != 0;
        if switch(ui, &mut on, words, hint) {
            if let Some(object) = doc.object_mut(id) {
                if on {
                    object.restriction |= bit;
                } else {
                    object.restriction &= !bit;
                }
            }
            edited = true;
        }
    }
    ui.add_space(6.0);
    // What may be added to the object.
    ui.horizontal_wrapped(|ui| {
        ui.label(RichText::new("Add:").strong());
        if action(ui, "Billboard", "a camera-facing picture").clicked() {
            let mesh = catalog.first().cloned().unwrap_or_default();
            doc.add_element(id, Element::Billboard(mesh));
            if let Some(index) = doc.object(id).map(|o| o.elements.len().saturating_sub(1)) {
                *selection = Selection::Element(id, index);
            }
            edited = true;
        }
        if action(ui, "Ground decal", "a picture lying on the ground").clicked() {
            let mesh = catalog.first().cloned().unwrap_or_default();
            doc.add_element(id, Element::Decal(mesh));
            edited = true;
        }
        if action(ui, "Mesh", "a model of its own").clicked() {
            let mesh = catalog.first().cloned().unwrap_or_default();
            doc.add_element(id, Element::Mesh(mesh));
            edited = true;
        }
        if action(ui, "Animated skin", "a skinned, animated model").clicked() {
            let mesh = catalog.first().cloned().unwrap_or_default();
            doc.add_element(id, Element::Skin(mesh));
            edited = true;
        }
        if action(
            ui,
            "Light",
            "a spherical light with the engine's near and far reach",
        )
        .clicked()
        {
            doc.add_element(id, Element::Light(LightElement::default()));
            edited = true;
        }
        if action(
            ui,
            "Sub-object",
            "an effect of its own, played in this object's frame",
        )
        .clicked()
        {
            let sub = doc.new_sub_object();
            let index = doc.add_element(id, Element::Sub(sub));
            if let Some(index) = index {
                *selection = Selection::Element(id, index);
            }
            edited = true;
        }
    });
    if id != doc.root {
        ui.add_space(4.0);
        if danger(
            ui,
            "Delete this sub-object",
            "removes the element that holds it; the effect keeps its other objects",
        )
        .clicked()
        {
            if let Some(parent) = parent_of(doc, id) {
                if let Some(index) = doc
                    .object(parent)
                    .and_then(|object| object.elements.iter().position(|e| *e == Element::Sub(id)))
                {
                    doc.remove_element(parent, index);
                    *selection = Selection::Object(parent);
                    edited = true;
                }
            }
        }
    }
    edited
}

/// The object that holds `id` as a sub-object.
fn parent_of(doc: &FxDoc, id: ObjectId) -> Option<ObjectId> {
    doc.objects
        .iter()
        .enumerate()
        .find(|(_, object)| object.elements.contains(&Element::Sub(id)))
        .map(|(index, _)| index)
}

/// A bone row: `BONE_NAMES` by index, for the object's own bone or its flight's source.
fn bone_combo(ui: &mut Ui, label: &str, doc: &mut FxDoc, id: ObjectId, source: bool) -> bool {
    let current = doc.object(id).map_or(0, |object| {
        if source {
            object.bone_source
        } else {
            object.bone
        }
    });
    let mut picked = usize::from(current);
    let mut changed = false;
    field(ui, label, |ui| {
        let selected = sf_render::effects::eval::BONE_NAMES
            .get(picked)
            .copied()
            .unwrap_or("root");
        field_combo(ui, format!("particle-bone-{id}-{source}"), selected, |ui| {
            for (index, name) in sf_render::effects::eval::BONE_NAMES.iter().enumerate() {
                if ui
                    .selectable_label(picked == index, *name)
                    .on_hover_text(format!("kDrwBone {}", bone_constant(index)))
                    .clicked()
                {
                    picked = index;
                    changed = true;
                }
            }
        });
    });
    if changed {
        if let Some(object) = doc.object_mut(id) {
            if source {
                object.bone_source = picked.min(255) as u8;
            } else {
                object.bone = picked.min(255) as u8;
            }
        }
    }
    changed
}

/// The `kDrwBone*` constant a bone index stands for, for the tooltip.
fn bone_constant(index: usize) -> &'static str {
    match index {
        0 => "kDrwBoneRoot",
        1 => "kDrwBoneMain",
        2 => "kDrwBoneChest",
        3 => "kDrwBoneHead",
        4 => "kDrwBoneCrown",
        5 => "kDrwBoneRightHand",
        6 => "kDrwBoneLeftHand",
        7 => "kDrwBoneRightPalm",
        8 => "kDrwBoneLeftPalm",
        11 => "kDrwBoneRightKnee",
        12 => "kDrwBoneLeftKnee",
        13 => "kDrwBoneRightFoot",
        14 => "kDrwBoneLeftFoot",
        15 => "kDrwBoneRightShoulder",
        16 => "kDrwBoneLeftShoulder",
        17 => "kDrwBoneRightEllbow",
        18 => "kDrwBoneLeftEllbow",
        19 => "kDrwBoneRightThigh",
        20 => "kDrwBoneLeftThigh",
        _ => "a bone the figure names",
    }
}

fn movie_params(ui: &mut Ui, doc: &mut FxDoc, selection: &mut Selection, id: ObjectId) -> bool {
    let mut edited = false;
    let Some(particles) = doc.movie_of(id).map(|movie| movie.particles) else {
        ui.label("This object plays no particles.");
        return false;
    };
    heading(ui, "Particles", Some("the object's movie"));
    let mut count = u32::from(particles);
    if slider_field(ui, "Count", |ui| {
        ui.add(egui::Slider::new(&mut count, 1..=500))
            .on_hover_text("how many copies of the movie's elements the object draws")
            .changed()
    }) {
        if let Some(movie) = doc.movie_mut(id) {
            movie.particles = count.min(u32::from(u16::MAX)) as u16;
        }
        edited = true;
    }
    ui.add_space(6.0);
    ui.label(RichText::new("Add a track").strong());
    ui.horizontal_wrapped(|ui| {
        let mut add = |ui: &mut Ui,
                       doc: &mut FxDoc,
                       role: Role,
                       kind: TrackKind,
                       label: &str,
                       hint: &str|
         -> bool {
            if action(ui, label, hint).clicked() {
                if let Some(track) = doc.add_track(id, role, kind) {
                    *selection = Selection::Track(id, role, track);
                }
                return true;
            }
            false
        };
        edited |= add(
            ui,
            doc,
            Role::Transform,
            TrackKind::Rotation {
                from: axis_angle([0.0, 0.0, 1.0], 0.0),
                to: axis_angle([0.0, 0.0, 1.0], std::f32::consts::PI * 2.0),
                spin: Spin::Far,
            },
            "Turn",
            "a full turn about the vertical, the shipped scripts' own default",
        );
        edited |= add(
            ui,
            doc,
            Role::Transform,
            TrackKind::Translation {
                from: [0.0; 3],
                to: [0.0, 0.0, 1.0],
            },
            "Move",
            "a translation in world units",
        );
        edited |= add(
            ui,
            doc,
            Role::Transform,
            TrackKind::Scale {
                from: [1.0; 3],
                to: [1.0; 3],
            },
            "Scale",
            "a size factor per axis",
        );
        edited |= add(
            ui,
            doc,
            Role::Colour,
            TrackKind::Colour {
                from: [1.0; 4],
                to: [1.0; 4],
            },
            "Colour",
            "the particle's colour and fade",
        );
        edited |= add(
            ui,
            doc,
            Role::TargetColour,
            TrackKind::Colour {
                from: [1.0; 4],
                to: [1.0; 4],
            },
            "Target tint",
            "the colour the target figure is tinted with",
        );
        edited |= add(
            ui,
            doc,
            Role::Numbers,
            TrackKind::Float { from: 0.0, to: 1.0 },
            "Particle count",
            "a factor of the particle count over the effect",
        );
        edited |= add(
            ui,
            doc,
            Role::Choose,
            TrackKind::Choose,
            "Element picker",
            "shows one of the object's elements at a time",
        );
        edited |= add(
            ui,
            doc,
            Role::GlobalTrail,
            TrackKind::Float { from: 0.0, to: 0.0 },
            "Global trail",
            "each particle sits where the flight was a moment ago",
        );
    });
    ui.add_space(4.0);
    ui.label(
        RichText::new(
            "A movie holds one colour, target tint, count, picker and global trail: adding a \
             second replaces the first.",
        )
        .small()
        .weak(),
    );
    edited
}

fn track_params(
    ui: &mut Ui,
    doc: &mut FxDoc,
    selection: &mut Selection,
    id: ObjectId,
    role: Role,
    track: usize,
) -> bool {
    let mut edited = false;
    let Some(entry) = doc.track(track).cloned() else {
        return false;
    };
    heading(
        ui,
        &format!("{} track", role.label()),
        Some(tree::kind_words(&entry.kind)),
    );
    // The timing.
    let mut timing = entry.timing;
    field(ui, "From", |ui| {
        ui.add(
            egui::DragValue::new(&mut timing.start)
                .speed(0.01)
                .range(-60.0..=60.0)
                .suffix(" s"),
        )
        .on_hover_text("when the track starts, on its own clock");
    });
    field(ui, "To", |ui| {
        ui.add(
            egui::DragValue::new(&mut timing.end)
                .speed(0.01)
                .range(-60.0..=60.0)
                .suffix(" s"),
        )
        .on_hover_text("when the track reaches its end value");
    });
    field(ui, "Clock", |ui| {
        field_combo(ui, "particle-clock", graph::dim_label(timing.dim), |ui| {
            for (value, label) in [
                (Dim::Time, "seconds since the effect began"),
                (Dim::TimeScaled, "the effect's progress"),
                (Dim::TimeToEnd, "seconds to the effect's end"),
                (Dim::TimeAbsolute, "the world clock"),
                (Dim::Particle, "the particle's index"),
                (Dim::Power, "the effect's power"),
                (Dim::Random, "a random value"),
                (Dim::TargetSize, "the target figure's size"),
                (Dim::Player, "the owner's colour"),
            ] {
                if ui.selectable_label(timing.dim == value, label).clicked() {
                    timing.dim = value;
                }
            }
        });
    });
    field(ui, "Play", |ui| {
        field_combo(ui, "particle-play", graph::play_label(timing.play), |ui| {
            for value in [
                Play::Looped,
                Play::Clamped,
                Play::Once,
                Play::Bounce,
                Play::Stretched,
                Play::Continuous,
            ] {
                if ui
                    .selectable_label(timing.play == value, graph::play_label(value))
                    .clicked()
                {
                    timing.play = value;
                }
            }
        });
    });
    field(ui, "Curve", |ui| {
        field_combo(
            ui,
            "particle-curve",
            graph::shape_label(timing.shape),
            |ui| {
                for value in [
                    Shape::Linear,
                    Shape::Cosine,
                    Shape::Sine,
                    Shape::Parabola,
                    Shape::NegParabola,
                    Shape::Random,
                ] {
                    if ui
                        .selectable_label(timing.shape == value, graph::shape_label(value))
                        .clicked()
                    {
                        timing.shape = value;
                    }
                }
            },
        );
    });
    match timing.trail {
        Trail::Off => {
            ui.horizontal_wrapped(|ui| {
                ui.label(RichText::new("Trail").color(style::theme(ui.ctx()).dim));
                if action(
                    ui,
                    "Give each particle its own moment",
                    "each particle runs ahead of the previous one",
                )
                .clicked()
                {
                    timing.trail = Trail::Constant(1.0);
                }
            });
        }
        Trail::Constant(k) => {
            let mut value = k;
            let mut off = false;
            field(ui, "Trail", |ui| {
                ui.spacing_mut().interact_size.x = SLIDER_NUMBER;
                if ui
                    .add(
                        egui::DragValue::new(&mut value)
                            .speed(0.05)
                            .range(-10.0..=10.0),
                    )
                    .on_hover_text(
                        "how far each particle runs ahead of the previous one, in ranges",
                    )
                    .changed()
                {
                    timing.trail = Trail::Constant(value);
                }
                off = action(ui, "Off", "every particle runs on the same moment").clicked();
            });
            if off {
                timing.trail = Trail::Off;
            }
        }
        Trail::Variable(other) => {
            ui.horizontal_wrapped(|ui| {
                ui.label(RichText::new("Trail").color(style::theme(ui.ctx()).dim));
                ui.label(format!("from a value track ({other})"));
                if action(ui, "Use a fixed trail", "a constant lead per particle").clicked() {
                    timing.trail = Trail::Constant(1.0);
                }
            });
        }
    }
    if let Some(table) = timing.table {
        ui.horizontal_wrapped(|ui| {
            ui.label(RichText::new("Path").color(style::theme(ui.ctx()).dim));
            ui.label(format!("table {table}"));
            if action(ui, "Use the curve instead", "drop the path table").clicked() {
                timing.table = None;
            }
        });
    }
    if timing != entry.timing {
        if let Some(slot) = doc.track_mut(track) {
            slot.timing = timing;
        }
        edited = true;
    }

    // The track's own values.
    ui.add_space(4.0);
    let Some(entry) = doc.track(track).cloned() else {
        return edited;
    };
    let mut kind = entry.kind;
    let kind_changed = match &mut kind {
        TrackKind::Float { from, to } => {
            let mut changed = field(ui, "Value from", |ui| {
                ui.add(egui::DragValue::new(from).speed(0.01)).changed()
            });
            changed |= field(ui, "to", |ui| {
                ui.add(egui::DragValue::new(to).speed(0.01)).changed()
            });
            changed
        }
        TrackKind::Translation { from, to } => {
            let mut changed = vec3_row(ui, "From", from, -200.0..=200.0, " units");
            changed |= vec3_row(ui, "To", to, -200.0..=200.0, " units");
            changed
        }
        TrackKind::Scale { from, to } => {
            let mut changed = vec3_row(ui, "Size from", from, 0.0..=50.0, "×");
            changed |= vec3_row(ui, "to", to, 0.0..=50.0, "×");
            changed
        }
        TrackKind::Colour { from, to } => {
            let mut changed = colour_row(ui, "Colour from", from);
            changed |= colour_row(ui, "to", to);
            changed
        }
        TrackKind::Rotation { from, to, spin } => {
            let mut changed = false;
            let (axis, min, max, _direction) = lua::axis_and_angles(*from, *to, *spin);
            let mut picked = nearest_axis(axis);
            let mut from_degrees = min.to_degrees();
            let mut to_degrees = max.to_degrees();
            field(ui, "Turns about", |ui| {
                let selected = AXES.get(picked).map_or("z", |(_, words)| *words);
                field_combo(ui, "particle-axis", selected, |ui| {
                    for (index, (_, words)) in AXES.iter().enumerate() {
                        if ui.selectable_label(picked == index, *words).clicked() {
                            picked = index;
                            changed = true;
                        }
                    }
                });
            });
            changed |= field(ui, "From", |ui| {
                ui.add(
                    egui::DragValue::new(&mut from_degrees)
                        .speed(1.0)
                        .suffix("\u{b0}"),
                )
                .changed()
            });
            changed |= field(ui, "to", |ui| {
                ui.add(
                    egui::DragValue::new(&mut to_degrees)
                        .speed(1.0)
                        .suffix("\u{b0}"),
                )
                .changed()
            });
            let mut spin_value = *spin;
            field(ui, "Direction", |ui| {
                field_combo(ui, "particle-spin", spin_words(spin_value), |ui| {
                    for value in [Spin::Far, Spin::Near, Spin::AsIs] {
                        if ui
                            .selectable_label(spin_value == value, spin_words(value))
                            .clicked()
                        {
                            spin_value = value;
                            changed = true;
                        }
                    }
                });
            });
            if changed {
                let (axis, _) = AXES.get(picked).copied().unwrap_or(([0.0, 0.0, 1.0], ""));
                *from = axis_angle(axis, from_degrees.to_radians());
                *to = axis_angle(axis, to_degrees.to_radians());
                *spin = spin_value;
            }
            changed
        }
        TrackKind::Table { points } => {
            let mut changed = false;
            let mut remove = None;
            for (index, (time, value)) in points.iter_mut().enumerate() {
                field(ui, &format!("Keyframe {}", index + 1), |ui| {
                    ui.spacing_mut().interact_size.x = KEYFRAME_NUMBER;
                    changed |= ui
                        .add(
                            egui::DragValue::new(time)
                                .speed(0.01)
                                .range(0.0..=1.0)
                                .custom_formatter(|v, _| format!("{:.3}", v)),
                        )
                        .on_hover_text("where on the range the keyframe sits")
                        .changed();
                    changed |= ui
                        .add(egui::DragValue::new(value).speed(0.05))
                        .on_hover_text("the value there")
                        .changed();
                    if widgets::icon_button(ui, Icon::Trash, "Remove this keyframe", true).clicked()
                    {
                        remove = Some(index);
                    }
                });
            }
            if let Some(index) = remove {
                if index < points.len() {
                    points.remove(index);
                    changed = true;
                }
            }
            if widgets::button(
                ui,
                ButtonKind::Default,
                Some(Icon::Plus),
                "Add a keyframe",
                true,
                "add a point a quarter of the range after the last one",
            )
            .clicked()
            {
                let time = points
                    .last()
                    .map_or(0.5, |(time, _)| (time + 0.25).min(1.0));
                graph::add_keyframe(points, time, 1.0);
                changed = true;
            }
            changed
        }
        TrackKind::Choose => {
            ui.label(
                RichText::new(
                    "Shows one of the object's elements at a time, chosen by this track's \
                     parameter over the element list.",
                )
                .small(),
            );
            false
        }
        TrackKind::Other | TrackKind::Sound { .. } => {
            ui.label(
                RichText::new(
                    "A sound or a mesh animation: the library keeps that the track is there, not \
                     what it names.",
                )
                .small(),
            );
            false
        }
    };
    if kind_changed {
        if let Some(slot) = doc.track_mut(track) {
            slot.kind = kind.clone();
        }
        edited = true;
    }
    // The curve, editable.
    if let Some(slot) = doc.track_mut(track) {
        ui.add_space(4.0);
        if graph::plot(ui, slot, 110.0) {
            edited = true;
        }
    }
    ui.add_space(4.0);
    if danger(ui, "Remove this track", "the object keeps its other tracks").clicked() {
        doc.remove_track(id, role, track);
        *selection = Selection::Movie(id);
        edited = true;
    }
    edited
}

#[allow(clippy::too_many_arguments)]
fn element_params(
    ui: &mut Ui,
    doc: &mut FxDoc,
    selection: &mut Selection,
    id: ObjectId,
    index: usize,
    catalog: &[String],
    state: &mut ParamsState,
    has_mesh: &dyn Fn(&str) -> bool,
) -> bool {
    let mut edited = false;
    let Some(element) = doc
        .object(id)
        .and_then(|object| object.elements.get(index))
        .cloned()
    else {
        return false;
    };
    heading(ui, &tree::element_words(&element), None);
    match element.clone() {
        Element::Billboard(mesh)
        | Element::Decal(mesh)
        | Element::Mesh(mesh)
        | Element::Skin(mesh) => {
            let mut name = mesh.clone();
            if field(ui, "Picture", |ui| {
                ui.add(crate::ui::widgets::line_edit(&mut name).desired_width(ui.available_width()))
                    .on_hover_text("the mesh the element draws (mesh/<name>.msb or .msh)")
                    .changed()
            }) {
                edited = true;
            }
            field(ui, "Find", |ui| {
                ui.add(
                    crate::ui::widgets::line_edit(&mut state.mesh_search)
                        .desired_width(ui.available_width())
                        .hint_text("part of a name"),
                );
            });
            let needle = state.mesh_search.to_lowercase();
            let mut shown = 0usize;
            ui.horizontal_wrapped(|ui| {
                for candidate in catalog {
                    if shown >= 24 {
                        break;
                    }
                    if !needle.is_empty() && !candidate.to_lowercase().contains(&needle) {
                        continue;
                    }
                    shown += 1;
                    if widgets::chip(ui, candidate, *candidate == name)
                        .on_hover_text(if has_mesh(candidate) {
                            "the install has this mesh"
                        } else {
                            "the install does not name this mesh"
                        })
                        .clicked()
                    {
                        name = candidate.clone();
                        edited = true;
                    }
                }
            });
            if !has_mesh(&name) {
                ui.colored_label(
                    crate::ui::style::EMBER_FORGE.sound,
                    "The install does not hold this mesh; the effect will draw nothing for it.",
                );
            }
            if edited {
                let replacement = match &element {
                    Element::Billboard(_) => Element::Billboard(name),
                    Element::Decal(_) => Element::Decal(name),
                    Element::Mesh(_) => Element::Mesh(name),
                    _ => Element::Skin(name),
                };
                if let Some(slot) = doc
                    .object_mut(id)
                    .and_then(|object| object.elements.get_mut(index))
                {
                    *slot = replacement;
                }
            }
        }
        Element::Light(light) => {
            let mut near = light.near;
            let mut far = light.far;
            let mut ambient = light.ambient;
            let mut directed = light.directed;
            field(ui, "Near reach", |ui| {
                near = drag(ui, near, 0.0..=24.0, " units");
            });
            field(ui, "Far reach", |ui| {
                far = drag(ui, far, 0.0..=24.0, " units");
            });
            let mut changed = near != light.near || far != light.far;
            changed |= colour_row3(ui, "Ambient", &mut ambient);
            changed |= colour_row3(ui, "Directed", &mut directed);
            if changed {
                if let Some(slot) = doc
                    .object_mut(id)
                    .and_then(|object| object.elements.get_mut(index))
                {
                    *slot = Element::Light(LightElement {
                        near,
                        far,
                        ambient,
                        directed,
                    });
                }
                edited = true;
            }
        }
        Element::Sub(sub) => {
            if action(
                ui,
                "Open the sub-object",
                "show the sub-object's own settings",
            )
            .clicked()
            {
                *selection = Selection::Object(sub);
            }
        }
    }
    ui.add_space(4.0);
    if danger(
        ui,
        "Remove this element",
        "the object keeps its other elements",
    )
    .clicked()
    {
        doc.remove_element(id, index);
        *selection = Selection::Object(id);
        edited = true;
    }
    edited
}

/// A drag value in the engine's units.
fn drag(ui: &mut Ui, value: f32, range: std::ops::RangeInclusive<f32>, suffix: &str) -> f32 {
    let mut out = value;
    ui.add(
        egui::DragValue::new(&mut out)
            .speed(0.05)
            .range(range)
            .suffix(suffix),
    );
    out
}

/// Three drag values on one row (a translation or a scale).
fn vec3_row(
    ui: &mut Ui,
    label: &str,
    values: &mut [f32; 3],
    range: std::ops::RangeInclusive<f32>,
    suffix: &str,
) -> bool {
    let mut changed = false;
    ui.label(RichText::new(label).color(style::theme(ui.ctx()).dim));
    ui.horizontal_wrapped(|ui| {
        for value in values.iter_mut() {
            changed |= ui
                .add(
                    egui::DragValue::new(value)
                        .speed(0.05)
                        .range(range.clone())
                        .suffix(suffix),
                )
                .changed();
        }
    });
    changed
}

/// A colour row: a swatch and the four channels in `0..=1`.
fn colour_row(ui: &mut Ui, label: &str, colour: &mut [f32; 4]) -> bool {
    colour_row_swatch(ui, label, colour, true)
}

/// A three-channel colour row (a light's ambient or directed term; alpha is not its own value).
fn colour_row3(ui: &mut Ui, label: &str, colour: &mut [f32; 3]) -> bool {
    let mut four = [colour[0], colour[1], colour[2], 1.0];
    let changed = colour_row_swatch(ui, label, &mut four, false);
    if changed {
        *colour = [four[0], four[1], four[2]];
    }
    changed
}

fn colour_row_swatch(ui: &mut Ui, label: &str, colour: &mut [f32; 4], alpha: bool) -> bool {
    let mut changed = false;
    ui.label(RichText::new(label).color(style::theme(ui.ctx()).dim));
    ui.horizontal_wrapped(|ui| {
        let size = egui::vec2(28.0, 14.0);
        let (rect, response) = ui.allocate_exact_size(size, egui::Sense::hover());
        let to_byte = |v: f32| (v.clamp(0.0, 1.0) * 255.0).round() as u8;
        ui.painter().rect_filled(
            rect,
            2.0,
            egui::Color32::from_rgba_unmultiplied(
                to_byte(colour[0]),
                to_byte(colour[1]),
                to_byte(colour[2]),
                if alpha { to_byte(colour[3]) } else { 255 },
            ),
        );
        let _ = response.on_hover_text("red, green, blue and alpha, 0 to 1");
        for channel in colour.iter_mut().take(if alpha { 4 } else { 3 }) {
            changed |= ui
                .add(
                    egui::DragValue::new(channel)
                        .speed(0.005)
                        .range(0.0..=1.0)
                        .fixed_decimals(2),
                )
                .changed();
        }
    });
    changed
}

/// The index of the axis in [`AXES`] nearest to `axis`.
fn nearest_axis(axis: [f32; 3]) -> usize {
    let mut best = 0usize;
    let mut best_dot = f32::MIN;
    for (index, (candidate, _)) in AXES.iter().enumerate() {
        let dot = candidate.iter().zip(axis).map(|(a, b)| a * b).sum::<f32>();
        if dot > best_dot {
            best_dot = dot;
            best = index;
        }
    }
    best
}

fn spin_words(spin: Spin) -> &'static str {
    match spin {
        Spin::Far => "the far way round (a full turn)",
        Spin::Near => "the near way round",
        Spin::AsIs => "as the two rotations stand",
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

    fn run(
        doc: &mut FxDoc,
        selection: &mut Selection,
        state: &mut ParamsState,
    ) -> egui::FullOutput {
        let ctx = egui::Context::default();
        let catalog = vec!["effect_spell_flare".to_string(), "effect_spark".to_string()];
        let mut output = ctx.run_pass(egui::RawInput::default(), |ctx| {
            ctx.root_ui(|ui| {
                params(ui, doc, selection, &catalog, state, &|mesh| {
                    mesh.starts_with("effect_")
                });
            });
        });
        output.textures_delta.clear();
        output
    }

    #[test]
    fn every_row_kind_draws_a_frame() {
        let mut doc = FxDoc::scratch("Panel", Some("effect_spell_flare"));
        doc.add_element(0, Element::Light(LightElement::default()));
        doc.add_element(0, Element::Decal("effect_pool".into()));
        let child = doc.new_sub_object();
        doc.add_element(0, Element::Sub(child));
        doc.add_element(child, Element::Skin("banner".into()));
        doc.add_track(
            0,
            Role::Transform,
            TrackKind::Translation {
                from: [0.0; 3],
                to: [0.0, 0.0, 1.0],
            },
        );
        doc.add_track(0, Role::Numbers, TrackKind::Float { from: 0.5, to: 1.0 });
        doc.add_track(0, Role::Choose, TrackKind::Choose);
        let mut state = ParamsState::default();
        for pick in [
            Selection::Object(0),
            Selection::Object(child),
            Selection::Movie(0),
            Selection::Element(0, 0),
            Selection::Element(0, 1),
        ] {
            let mut selection = pick;
            let output = run(&mut doc, &mut selection, &mut state);
            assert!(!output.shapes.is_empty(), "{pick:?} drew nothing");
        }
        for (_, track) in doc.tracks_of(0) {
            let role = doc.role_of(0, track).expect("the track has a role");
            let mut selection = Selection::Track(0, role, track);
            let output = run(&mut doc, &mut selection, &mut state);
            assert!(!output.shapes.is_empty(), "track {track} drew nothing");
        }
    }

    #[test]
    fn the_nearest_axis_is_the_one_the_rotation_turns_about() {
        assert_eq!(nearest_axis([0.0, 0.0, 1.0]), 0);
        assert_eq!(nearest_axis([0.0, -1.0, 0.0]), 5);
        assert_eq!(nearest_axis([-1.0, 0.0, 0.0]), 3);
        let spin = spin_words(Spin::Far);
        assert!(spin.contains("full turn"));
    }

    #[test]
    fn a_light_and_a_colour_round_trip_through_the_panel_state() {
        let mut doc = FxDoc::scratch("Lights", None);
        doc.add_element(
            0,
            Element::Light(LightElement {
                near: 1.0,
                far: 6.0,
                ambient: [0.5, 0.5, 0.5],
                directed: [1.0, 0.0, 0.0],
            }),
        );
        let mut state = ParamsState::default();
        let mut selection = Selection::Element(0, 0);
        let before = doc.objects[0].elements[0].clone();
        let _ = run(&mut doc, &mut selection, &mut state);
        assert_eq!(
            doc.objects[0].elements[0], before,
            "a still frame changes nothing"
        );
    }
}
