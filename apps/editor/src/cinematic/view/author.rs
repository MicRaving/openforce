// SPDX-License-Identifier: GPL-3.0-or-later
//! Cutscene authoring in the Cinematics panel (`docs/spec/CUTSCENE-01.md` CUTSCENE-01-25).
//!
//! Three things live here, all on top of the script patches of [`super::super::timeline`] and the
//! block catalogue of [`super::super::palette`]:
//!
//! * **State-level undo and redo.** Every authoring edit patches the script bytes and writes the
//!   result into the mod's copy; before it does, the bytes it replaces are kept as a snapshot.
//!   [`CinematicState::undo`] writes the snapshot back and keeps the bytes it replaced for redo.
//! * **The editing operations** on the state ([`CinematicState::add_block`], `move_blocks`,
//!   `resize_block`, `delete_blocks`, `set_block_values`, `add_preset`, `new_cutscene`), also
//!   reachable by the scripted steps `cinematic:new=`, `add=`, `set=`, `delete=`, `undo`, `redo`.
//! * **The panels**: the block palette with presets (right bar), the block settings form, and the
//!   timeline itself with its drag, resize, multi-select, snapping and drop targets.

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};

use egui::RichText;

use super::super::model::{Item as TimelineItem, TrackKind};
use super::super::palette::{self, FieldKind, Group, Kind};
use super::super::parse::{self, ScriptFile, Value};
use super::super::timeline::{self as tl, Slot};
use super::super::writer::{self, number_text, ValueDoc};
use super::{
    detail_panel, shorten, tick_step, track_colour, CinematicState, ERROR, LABEL_W, OK, ROW,
    SELECTED, WEAK,
};
use crate::cinematic::edit::{self, CinematicEdit};
use crate::ui::history::{Hook, Owner};
use crate::ui::widgets::{self, ComboWidth};

/// The width of the grab zone at a resizable block's right edge, in pixels.
pub(super) const EDGE: f32 = 6.0;
/// How near (pixels) a dragged time must come to a block or a whole second to snap to it.
const SNAP_PX: f32 = 6.0;
/// Undo steps kept.
const HISTORY: usize = 200;

/// Which of the right bar's two pages is shown.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(super) enum Panel {
    /// The block palette, the presets and "New cutscene".
    #[default]
    Blocks,
    /// The selected block's form.
    Settings,
}

/// What a click or a drag from the palette places.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Armed {
    Kind(&'static str),
    Preset(usize),
    /// A **wait**: an empty step at the drop time, which is how the shipped scripts hold a scene
    /// still (a step's key is the wait; CUTSCENE-01-01). Not an action: the drop adds only the
    /// step's key, `[<time>] = {}`.
    Wait,
}

/// A drag in progress on the timeline.
#[derive(Clone, Debug, PartialEq)]
pub(super) enum Gesture {
    /// Blocks being moved: the grab offset (GD steps from the primary block's start to the
    /// pointer), the primary block's start time and row, and where the drop would land.
    Move {
        slots: Vec<Slot>,
        primary: Slot,
        grab: f64,
        from_time: u32,
        from_row: usize,
        to_time: u32,
        to_row: Option<usize>,
    },
    /// A block's right edge being dragged.
    Resize {
        slot: Slot,
        kind: &'static str,
        start: u32,
        to_len: u32,
    },
    /// A drag in the empty timeline drawing its selection box (EDAUD-16): the corner the drag
    /// started at, in window points. What the box touches is the selection at its release.
    Box { from: egui::Pos2 },
}

/// The script bytes before one edit.
#[derive(Clone, Debug)]
struct Snapshot {
    platform: u32,
    name: String,
    scene: usize,
    bytes: Vec<u8>,
    label: String,
    /// Side files the edit created (a new camera's spline): applying this snapshot deletes them.
    created: Vec<PathBuf>,
    /// Side files to write back when this snapshot is applied (the redo of a deleted spline).
    restore: Vec<(PathBuf, Vec<u8>)>,
}

/// A camera program found on the map's other scenes, which a new scene can copy.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct Borrowable {
    pub file: String,
    pub program: String,
    pub text: String,
    pub seconds: String,
}

/// All of the authoring state the panel keeps between frames.
#[derive(Debug)]
pub(super) struct AuthorState {
    undo: Vec<Snapshot>,
    redo: Vec<Snapshot>,
    /// The project History's hook (UX-06): one named step per committed edit, never on undo/redo.
    steps: Hook,
    /// A creation runs with the hook quiet: a new scene clears its own stacks, so a step that
    /// could not be undone must not reach the list.
    quiet: bool,
    /// Side files the edit in progress has written; the next snapshot takes them.
    pending_created: Vec<PathBuf>,
    /// The blocks selected (the primary one is also `CinematicState::selection`).
    pub multi: BTreeSet<Slot>,
    pub panel: Panel,
    pub query: String,
    pub armed: Option<Armed>,
    pub gesture: Option<Gesture>,
    /// The block the settings form shows, and its values as text.
    pub form_slot: Option<Slot>,
    pub form: Vec<(String, String)>,
    pub form_time: String,
    pub form_error: Option<String>,
    /// Rows that hold no block yet.
    pub extra_rows: Vec<TrackKind>,
    pub new_title: String,
    pub new_platform: String,
    pub preset_actors: [String; 2],
    pub row_actor: String,
    pub length_form: String,
    pub snap: bool,
    /// NPC names the shell may supply (`CinematicState::set_npc_names`).
    pub npc_names: BTreeMap<u32, String>,
    pub borrowable: Vec<Borrowable>,
    pub borrow_loaded: bool,
    /// The speech lookup (mod -> loose -> paks) and what it found, per (speaker, tag).
    speech: SpeechLookup,
    pub speech_filter: String,
    /// A speech file the user asked to hear (a picker row's or the found file's Listen button):
    /// the shell hands it to the media window's voice after the frame.
    pub listen: Option<String>,
    /// The block whose cell the next scene-view click fills in.
    pub pick_for: Option<PickFor>,
    /// The trigger form: the chosen kind and its values.
    pub trigger_kind: String,
    pub trigger_form: Vec<(String, String)>,
    pub trigger_error: Option<String>,
    /// A recording the modder picked while the mod already holds that tag's file: the panel asks
    /// before replacing it, and this is the file and the tag it was picked for.
    pub pending_speech: Option<(PathBuf, String)>,
}

/// What a click on the scene view fills in.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum PickFor {
    Block,
    Trigger,
}

/// The speech lookup of the settings form, opened once per install and mod folder.
#[derive(Default)]
struct SpeechLookup {
    key: String,
    source: Option<super::super::audio::Source>,
    found: BTreeMap<(u32, String), Option<String>>,
    files: Option<Vec<String>>,
}

impl std::fmt::Debug for SpeechLookup {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "SpeechLookup({} found)", self.found.len())
    }
}

impl Default for AuthorState {
    fn default() -> Self {
        AuthorState {
            undo: Vec::new(),
            redo: Vec::new(),
            steps: Hook::new(),
            quiet: false,
            pending_created: Vec::new(),
            multi: BTreeSet::new(),
            panel: Panel::Blocks,
            query: String::new(),
            armed: None,
            gesture: None,
            form_slot: None,
            form: Vec::new(),
            form_time: String::new(),
            form_error: None,
            extra_rows: Vec::new(),
            new_title: String::new(),
            new_platform: String::new(),
            preset_actors: [String::new(), String::new()],
            row_actor: String::new(),
            length_form: String::new(),
            snap: true,
            npc_names: BTreeMap::new(),
            borrowable: Vec::new(),
            borrow_loaded: false,
            speech: SpeechLookup::default(),
            speech_filter: String::new(),
            listen: None,
            pick_for: None,
            trigger_kind: String::new(),
            trigger_form: Vec::new(),
            trigger_error: None,
            pending_speech: None,
        }
    }
}

// ---------------------------------------------------------------- geometry (pure)

/// The timeline's horizontal scale: `left` is the x of time 0, `zoom` the pixels per second.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) struct Geometry {
    pub left: f32,
    pub zoom: f32,
}

impl Geometry {
    /// Pixels per GD step (1/10 s).
    pub fn px_per_gd(&self) -> f32 {
        self.zoom / 10.0
    }

    /// The x of a time in GD steps.
    pub fn x_of(&self, gd: f64) -> f32 {
        self.left + gd as f32 * self.px_per_gd()
    }

    /// The time in GD steps under an x (may be negative left of the origin).
    pub fn gd_at(&self, x: f32) -> f64 {
        f64::from((x - self.left) / self.px_per_gd().max(1e-3))
    }
}

/// The row under a y, given the y of the first row and the number of rows.
pub(super) fn row_at(y: f32, first_row_top: f32, rows: usize) -> Option<usize> {
    if y < first_row_top {
        return None;
    }
    let row = ((y - first_row_top) / ROW) as usize;
    (row < rows).then_some(row)
}

/// A block's rectangle: a marker 9 px wide, or its length when the kind has one (at least 14 px
/// so that the edge can be grabbed). `stack` offsets blocks that share a time on a row.
pub(super) fn block_rect(
    geo: Geometry,
    row_top: f32,
    time: u32,
    len: Option<u32>,
    stack: usize,
) -> egui::Rect {
    let x = geo.x_of(f64::from(time)) + (stack.min(4) as f32) * 3.0;
    let width = match len {
        Some(len) => (len as f32 * geo.px_per_gd()).max(14.0),
        None => 9.0,
    };
    egui::Rect::from_min_size(
        egui::pos2(x - 2.0, row_top + 3.0),
        egui::vec2(width, ROW - 6.0),
    )
}

/// What a pointer at `pos` grabs of a block: its right edge (only when `resizable`) or its body.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Grab {
    Body,
    RightEdge,
}

pub(super) fn grab_of(rect: egui::Rect, resizable: bool, pos: egui::Pos2) -> Option<Grab> {
    if !rect.expand(3.0).contains(pos) {
        return None;
    }
    if resizable && pos.x >= rect.right() - EDGE {
        return Some(Grab::RightEdge);
    }
    Some(Grab::Body)
}

/// The time a drag lands on, snapped to the candidates and whole seconds when `snap`, else to
/// the nearest GD step.
pub(super) fn landing(raw: f64, candidates: &[u32], geo: Geometry, snap: bool) -> u32 {
    if snap {
        tl::snap_time(raw, candidates, geo.px_per_gd(), SNAP_PX)
    } else {
        raw.max(0.0).round() as u32
    }
}

/// A one-line label for an NPC id: "avatar" for 0, the name the shell supplied, else the id.
pub(super) fn npc_label(names: &BTreeMap<u32, String>, npc: u32) -> String {
    match (npc, names.get(&npc)) {
        (0, None) => "avatar (0)".to_string(),
        (_, Some(name)) => format!("{name} ({npc})"),
        _ => format!("npc {npc}"),
    }
}

/// An NPC's name alone (the id goes in a tooltip): the avatar is "Avatar".
pub(super) fn name_only(names: &BTreeMap<u32, String>, npc: u32) -> String {
    match names.get(&npc) {
        Some(name) => name.clone(),
        None if npc == 0 => "Avatar".to_string(),
        None => format!("npc {npc}"),
    }
}

/// `npc 3107` in a block label read as the NPC's name (the id stays in the block's tooltip).
pub(super) fn named_label(label: &str, name_of: &mut dyn FnMut(u32) -> String) -> String {
    let mut out = String::with_capacity(label.len());
    let mut rest = label;
    while let Some(at) = rest.find("npc ") {
        let (before, after) = rest.split_at(at);
        out.push_str(before);
        let digits: String = after[4..]
            .chars()
            .take_while(char::is_ascii_digit)
            .collect();
        match digits.parse::<u32>() {
            Ok(id) if !digits.is_empty() => {
                out.push_str(&name_of(id));
                rest = &after[4 + digits.len()..];
            }
            _ => {
                out.push_str("npc ");
                rest = &after[4..];
            }
        }
    }
    out.push_str(rest);
    out
}

/// The language picker's label: the UI lane's `ui::language_name`.
pub(super) fn language_label(index: u8) -> String {
    crate::ui::language_name(usize::from(index))
}

/// A track named in a scripted step: `camera`, `text`, `effect`, `sound`, `event`, `actor:N`.
pub(super) fn parse_track(text: &str) -> Result<TrackKind, String> {
    let lower = text.trim().to_ascii_lowercase();
    match lower.as_str() {
        "camera" => Ok(TrackKind::Camera),
        "text" | "speech" => Ok(TrackKind::Text),
        "effect" | "effects" => Ok(TrackKind::Effect),
        "sound" => Ok(TrackKind::Sound),
        "event" | "events" => Ok(TrackKind::Event),
        "avatar" => Ok(TrackKind::Actor(0)),
        other => {
            let digits = other
                .strip_prefix("actor")
                .or_else(|| other.strip_prefix("npc"))
                .map(|rest| rest.trim_start_matches([':', ' ', '=']))
                .unwrap_or("");
            digits.parse::<u32>().map(TrackKind::Actor).map_err(|_| {
                format!("`{text}` is not a track (camera, text, effect, sound, event, actor:N)")
            })
        }
    }
}

// ---------------------------------------------------------------- the state operations

impl CinematicState {
    /// Whether an authoring edit can be undone.
    pub fn can_undo(&self) -> bool {
        !self.author.undo.is_empty()
    }

    /// Take the project History steps the edits since the last drain noted (UX-06). The shell
    /// drains this once per frame, exactly as it drains the map's and the table document's hooks.
    pub fn take_steps(&mut self) -> Vec<crate::ui::history::Step> {
        self.author.steps.take()
    }

    /// Whether an undone edit can be redone.
    pub fn can_redo(&self) -> bool {
        !self.author.redo.is_empty()
    }

    /// Take back the last authoring edit.
    pub fn undo(&mut self) -> Result<(), String> {
        self.step_history(true)
    }

    /// Bring back the last undone edit.
    pub fn redo(&mut self) -> Result<(), String> {
        self.step_history(false)
    }

    /// Give the actor picker NPC names (npc id -> name); the shell may know them from the map.
    pub fn set_npc_names(&mut self, names: BTreeMap<u32, String>) {
        self.author.npc_names = names;
    }

    fn step_history(&mut self, undo: bool) -> Result<(), String> {
        let snap = if undo {
            self.author.undo.pop()
        } else {
            self.author.redo.pop()
        }
        .ok_or_else(|| {
            if undo {
                "nothing to undo".to_string()
            } else {
                "nothing to redo".to_string()
            }
        })?;
        let current = if self.open.as_ref() == Some(&(snap.platform, snap.name.clone())) {
            self.source.clone().unwrap_or_default()
        } else {
            crate::staged::read(&self.read_path(snap.platform, &snap.name)).unwrap_or_default()
        };
        if let Err(error) = self.store(snap.platform, &snap.name, &snap.bytes) {
            if undo {
                self.author.undo.push(snap);
            } else {
                self.author.redo.push(snap);
            }
            return Err(error);
        }
        // The side files swap places: what this snapshot deletes, the opposite one writes back,
        // and the other way round.
        let mut restore = Vec::new();
        for path in &snap.created {
            if let Some(bytes) = crate::staged::read(path) {
                restore.push((path.clone(), bytes));
            }
            let _ = crate::staged::remove(path);
        }
        let mut created = Vec::new();
        for (path, bytes) in &snap.restore {
            if let Some(parent) = path.parent() {
                let _ = std::fs::create_dir_all(parent);
            }
            if crate::script::buffer::write_atomic(path, bytes).is_ok() {
                created.push(path.clone());
            }
        }
        let opposite = Snapshot {
            bytes: current,
            created,
            restore,
            ..snap.clone()
        };
        if undo {
            self.author.redo.push(opposite);
        } else {
            self.author.undo.push(opposite);
        }
        self.reopen_keeping_scene(snap.platform, &snap.name, snap.scene)?;
        self.notice = Some((
            false,
            format!("{} {}", if undo { "undid" } else { "redid" }, snap.label),
        ));
        Ok(())
    }

    /// Write bytes into the mod's copy of a platform script (checked as Lua first).
    fn store(&self, platform: u32, name: &str, bytes: &[u8]) -> Result<(), String> {
        let mod_dir = self.mod_path().ok_or_else(|| {
            "the project has no mod folder; a cutscene edit needs one to write into".to_string()
        })?;
        sf_lua::check(name, bytes).map_err(|e| format!("the edited script does not parse: {e}"))?;
        let dir = mod_dir.join("script").join(format!("p{platform}"));
        std::fs::create_dir_all(&dir).map_err(|e| format!("{}: {e}", dir.display()))?;
        let target = dir.join(name);
        crate::script::buffer::write_atomic(&target, bytes)
            .map_err(|e| format!("{}: {e}", target.display()))
    }

    /// Re-read a script and keep the scene that was being edited.
    fn reopen_keeping_scene(
        &mut self,
        platform: u32,
        name: &str,
        scene: usize,
    ) -> Result<(), String> {
        self.open_script(platform, name)?;
        if scene < self.cutscenes.len() {
            self.scene = scene;
            self.rebuild();
        }
        self.author.multi.clear();
        self.author.form_slot = None;
        self.prune_rows();
        Ok(())
    }

    /// Rows added by hand that the timeline now has a track for are dropped from the extras.
    fn prune_rows(&mut self) {
        if let Some(timeline) = &self.timeline {
            let kinds: Vec<TrackKind> = timeline.tracks.iter().map(|track| track.kind).collect();
            self.author.extra_rows.retain(|kind| !kinds.contains(kind));
        }
    }

    /// Patch the open scene's script: `f` gets the current bytes and the scene index and returns
    /// the new bytes. The edit is written into the mod's copy, the old bytes are kept for undo,
    /// and the panel re-reads the file.
    pub(super) fn edit_bytes<F>(&mut self, label: &str, f: F) -> Result<(), String>
    where
        F: FnOnce(&[u8], usize) -> Result<Vec<u8>, String>,
    {
        let (platform, name) = self
            .open
            .clone()
            .ok_or_else(|| "open a cutscene script first".to_string())?;
        let before = self
            .source
            .clone()
            .ok_or_else(|| "no cutscene script is open".to_string())?;
        let scene = self.scene;
        let after = f(&before, scene)?;
        if after == before {
            return Ok(());
        }
        self.store(platform, &name, &after)?;
        self.author.undo.push(Snapshot {
            platform,
            name: name.clone(),
            scene,
            bytes: before,
            label: label.to_string(),
            created: std::mem::take(&mut self.author.pending_created),
            restore: Vec::new(),
        });
        if self.author.undo.len() > HISTORY {
            self.author.undo.remove(0);
        }
        self.author.redo.clear();
        // One edit, one step in the project History (UX-06). Undo and redo write snapshots
        // directly, so they never reach this commit point and note nothing.
        if !self.author.quiet {
            self.author.steps.note(Owner::Cutscene, label.to_string());
        }
        self.reopen_keeping_scene(platform, &name, scene)?;
        self.notice = Some((false, label.to_string()));
        Ok(())
    }

    /// The script action at a slot of the open scene.
    pub(super) fn slot_item(&self, slot: Slot) -> Option<&parse::Item> {
        self.cutscenes
            .get(self.scene)?
            .steps
            .get(slot.step)?
            .items
            .get(slot.item)
    }

    /// The time (GD steps) of a slot's step.
    pub(super) fn slot_time(&self, slot: Slot) -> Option<u32> {
        Some(self.cutscenes.get(self.scene)?.steps.get(slot.step)?.key)
    }

    /// The block's length in GD steps: a camera block runs its program's window, an effect its
    /// `Length`; other blocks have none.
    pub(super) fn block_length(&self, item: &TimelineItem) -> Option<u32> {
        if let Some(program) = &item.program {
            let seconds = self.programs.get(program)?.duration();
            return Some((seconds * 10.0).round().max(0.0) as u32);
        }
        let kind = palette::kind(&item.name)?;
        kind.length?;
        let action = self.slot_item(Slot {
            step: item.step,
            item: item.action,
        })?;
        let (field, per_gd) = kind.length?;
        Some((action.number(field)? / per_gd).round().max(0.0) as u32)
    }

    /// Select exactly these blocks (the first is the primary one).
    pub(super) fn select_slots(&mut self, slots: &[Slot]) {
        self.author.multi = slots.iter().copied().collect();
        self.selection = slots.first().and_then(|slot| {
            self.timeline
                .as_ref()
                .and_then(|timeline| timeline.find(slot.step, slot.item))
        });
        self.form_for = None;
        self.author.form_slot = None;
    }

    /// The blocks selected now.
    pub fn selected_slots(&self) -> Vec<Slot> {
        let mut out: Vec<Slot> = self.author.multi.iter().copied().collect();
        if out.is_empty() {
            if let Some((track, index)) = self.selection {
                if let Some(item) = self
                    .timeline
                    .as_ref()
                    .and_then(|timeline| timeline.tracks.get(track))
                    .and_then(|row| row.items.get(index))
                {
                    out.push(Slot {
                        step: item.step,
                        item: item.action,
                    });
                }
            }
        }
        out
    }

    /// The camera program a new camera block starts with: the first the file defines.
    fn default_program(&self) -> Result<String, String> {
        self.programs.keys().next().cloned().ok_or_else(|| {
            "this file defines no camera program yet; open the Blocks page's \"Camera programs on this map\" to copy one in"
                .to_string()
        })
    }

    /// Add a block of `kind` on `track` at `time` (GD steps) with starting values, and select it.
    pub fn add_block(
        &mut self,
        kind_name: &str,
        track: TrackKind,
        time: u32,
    ) -> Result<(), String> {
        self.add_block_with(kind_name, track, time, None)
    }

    /// [`CinematicState::add_block`] with the camera program a camera block names.
    pub(super) fn add_block_with(
        &mut self,
        kind_name: &str,
        track: TrackKind,
        time: u32,
        program_name: Option<&str>,
    ) -> Result<(), String> {
        let kind =
            palette::kind(kind_name).ok_or_else(|| format!("no block called {kind_name}"))?;
        if !palette::fits(kind, track) {
            return Err(format!(
                "{} does not go on the {} row",
                kind.label,
                track.label()
            ));
        }
        let actor = match track {
            TrackKind::Actor(id) => Some(id),
            _ => None,
        };
        let program = if kind.name == "ExecuteCameraScript" {
            match program_name {
                Some(name) => Some(name.to_string()),
                None => Some(self.default_program()?),
            }
        } else {
            None
        };
        let values = palette::starter(kind, actor, None, program.as_deref());
        let item = palette::build(kind, &values)?;
        let text = item.render();
        self.edit_bytes(
            &format!("add {}", kind.label.to_lowercase()),
            |src, scene| tl::add_action(src, scene, time, &text),
        )?;
        if let Some(slot) = self
            .source
            .as_deref()
            .and_then(|src| tl::last_slot_at(src, self.scene, time, kind.name))
        {
            self.select_slots(&[slot]);
        }
        Ok(())
    }

    /// Add a **wait** at `time`: a step with no action, which is the shipped scripts' own way to
    /// hold a scene still (a step's key is its wait, CUTSCENE-01-01).
    pub fn add_wait(&mut self, time: u32) -> Result<(), String> {
        if self
            .cutscenes
            .get(self.scene)
            .is_some_and(|scene| scene.steps.iter().any(|step| step.key == time))
        {
            return Err(format!(
                "{} already has a step; a wait is a time of its own",
                tl::time_text(time)
            ));
        }
        self.edit_bytes("add a wait", |src, scene| {
            tl::add_empty_step(src, scene, time)
        })
    }

    /// Add a preset at `time`: its blocks come with the actors and the cell given.
    pub fn add_preset(
        &mut self,
        index: usize,
        time: u32,
        actors: [u32; 2],
        cell: (u16, u16),
    ) -> Result<(), String> {
        let preset = palette::PRESETS
            .get(index)
            .ok_or_else(|| format!("no preset {index}"))?;
        let blocks = palette::expand(preset, time, actors, cell)?;
        let texts: Vec<(u32, String)> = blocks
            .iter()
            .map(|(at, item)| (*at, item.render()))
            .collect();
        self.edit_bytes(
            &format!("add the preset \"{}\"", preset.label),
            |src, scene| {
                let mut bytes = src.to_vec();
                for (at, text) in &texts {
                    bytes = tl::add_action(&bytes, scene, *at, text)?;
                }
                Ok(bytes)
            },
        )
    }

    /// Move blocks by `delta` GD steps; onto the actor row `to` when it is an actor row (the
    /// blocks' `NpcId` follows it). Returns the slots the blocks now hold.
    pub fn move_blocks(
        &mut self,
        slots: &[Slot],
        delta: i64,
        to: Option<TrackKind>,
    ) -> Result<Vec<Slot>, String> {
        let retarget = match to {
            Some(TrackKind::Actor(npc)) => Some(npc),
            _ => None,
        };
        let mut kinds = Vec::new();
        for slot in slots {
            let item = self
                .slot_item(*slot)
                .ok_or_else(|| "a selected block is gone".to_string())?;
            let kind = palette::kind(&item.name);
            if let (Some(track), Some(kind)) = (to, kind) {
                if !palette::fits(kind, track) {
                    return Err(format!(
                        "{} does not go on the {} row",
                        kind.label,
                        track.label()
                    ));
                }
            }
            kinds.push(
                item.arg("NpcId").is_some() && kind.is_some_and(|kind| kind.name != "CutSceneSay"),
            );
        }
        let mut moved: Vec<Slot> = Vec::new();
        let label = if slots.len() == 1 {
            "move a block".to_string()
        } else {
            format!("move {} blocks", slots.len())
        };
        self.edit_bytes(&label, |src, scene| {
            let (mut bytes, now) = tl::move_actions(src, scene, slots, delta)?;
            if let Some(npc) = retarget {
                for (slot, has) in now.iter().zip(&kinds) {
                    if *has {
                        bytes = tl::set_arguments(
                            &bytes,
                            scene,
                            *slot,
                            &[("NpcId".to_string(), Some(ValueDoc::Number(f64::from(npc))))],
                        )?;
                    }
                }
            }
            moved = now;
            Ok(bytes)
        })?;
        self.select_slots(&moved);
        Ok(moved)
    }

    /// Make a block `len` GD steps long (kinds with a length only).
    pub fn resize_block(&mut self, slot: Slot, len: u32) -> Result<(), String> {
        let item = self
            .slot_item(slot)
            .ok_or_else(|| "the block is gone".to_string())?;
        let kind = palette::kind(&item.name)
            .ok_or_else(|| format!("{} is not a block the editor knows", item.name))?;
        let (field, value) = palette::length_value(kind, len.max(1))
            .ok_or_else(|| format!("{} has no length to change", kind.label))?;
        self.edit_bytes(
            &format!("resize {}", kind.label.to_lowercase()),
            |src, scene| {
                tl::set_arguments(
                    src,
                    scene,
                    slot,
                    &[(field.to_string(), Some(ValueDoc::Number(value)))],
                )
            },
        )?;
        self.select_slots(&[slot]);
        Ok(())
    }

    /// Delete blocks.
    pub fn delete_blocks(&mut self, slots: &[Slot]) -> Result<(), String> {
        if slots.is_empty() {
            return Err("nothing is selected".to_string());
        }
        let label = if slots.len() == 1 {
            "delete a block".to_string()
        } else {
            format!("delete {} blocks", slots.len())
        };
        self.edit_bytes(&label, |src, scene| tl::remove_actions(src, scene, slots))?;
        self.selection = None;
        Ok(())
    }

    /// Delete the selected blocks.
    pub fn delete_selected(&mut self) -> Result<(), String> {
        let slots = self.selected_slots();
        self.delete_blocks(&slots)
    }

    /// Put a block at another time (seconds).
    pub fn set_block_time(&mut self, slot: Slot, seconds: f64) -> Result<(), String> {
        if !seconds.is_finite() || seconds < 0.0 {
            return Err("the time must be zero or more seconds".to_string());
        }
        let now = self
            .slot_time(slot)
            .ok_or_else(|| "the block is gone".to_string())?;
        let to = (seconds * 10.0).round() as i64;
        self.move_blocks(&[slot], to - i64::from(now), None)
            .map(|_| ())
    }

    /// Write form values into a block: every parameter of its kind, validated first.
    pub fn set_block_values(
        &mut self,
        slot: Slot,
        values: &[(String, String)],
    ) -> Result<(), String> {
        let item = self
            .slot_item(slot)
            .ok_or_else(|| "the block is gone".to_string())?;
        let kind = palette::kind(&item.name)
            .ok_or_else(|| format!("{} is not a block the editor knows", item.name))?;
        let doc = palette::build(kind, values)?;
        let mut changes: Vec<(String, Option<ValueDoc>)> = Vec::new();
        for field in kind.fields {
            match doc.arg(field.name) {
                Some(value) => {
                    let unchanged = item
                        .arg(field.name)
                        .is_some_and(|own| value_matches(&own.value, value));
                    if !unchanged {
                        changes.push((field.name.to_string(), Some(value.clone())));
                    }
                }
                None => {
                    if item.arg(field.name).is_some() {
                        changes.push((field.name.to_string(), None));
                    }
                }
            }
        }
        if changes.is_empty() {
            return Ok(());
        }
        self.edit_bytes(
            &format!("change {}", kind.label.to_lowercase()),
            |src, scene| tl::set_arguments(src, scene, slot, &changes),
        )?;
        self.select_slots(&[slot]);
        Ok(())
    }

    /// Set one named parameter of the selected block (the `cinematic:set=FIELD,VALUE` step).
    pub fn set_selected_field(&mut self, field: &str, value: &str) -> Result<(), String> {
        let slot = *self
            .selected_slots()
            .first()
            .ok_or_else(|| "select a block first".to_string())?;
        if field.eq_ignore_ascii_case("time") || field.eq_ignore_ascii_case("at") {
            let seconds = value
                .trim()
                .parse::<f64>()
                .map_err(|_| format!("`{value}` is not a time in seconds"))?;
            return self.set_block_time(slot, seconds);
        }
        let item = self
            .slot_item(slot)
            .ok_or_else(|| "the block is gone".to_string())?;
        let kind = palette::kind(&item.name)
            .ok_or_else(|| format!("{} is not a block the editor knows", item.name))?;
        let known = kind
            .fields
            .iter()
            .find(|own| own.name.eq_ignore_ascii_case(field))
            .ok_or_else(|| {
                let names: Vec<&str> = kind.fields.iter().map(|own| own.name).collect();
                format!(
                    "{} has no parameter {field} (it has: {})",
                    kind.label,
                    names.join(", ")
                )
            })?;
        let mut values = self.form_values_of(slot);
        match values
            .iter_mut()
            .find(|(name, _)| name.eq_ignore_ascii_case(known.name))
        {
            Some(own) => own.1 = value.to_string(),
            None => values.push((known.name.to_string(), value.to_string())),
        }
        self.set_block_values(slot, &values)
    }

    /// The scene's length: its last step. A longer scene gets an empty step at the end (or its
    /// empty last step moves there); a shorter one is refused while a block starts after it.
    pub fn set_scene_length(&mut self, seconds: f64) -> Result<(), String> {
        if !seconds.is_finite() || seconds <= 0.0 {
            return Err("the scene must be longer than zero seconds".to_string());
        }
        let scene = self.scene;
        let to = (seconds * 10.0).round() as u32;
        let (last, last_key, empty, busiest) = {
            let cut = self
                .cutscenes
                .get(scene)
                .ok_or_else(|| "no cutscene is open".to_string())?;
            let (last, step) = cut
                .steps
                .iter()
                .enumerate()
                .max_by_key(|(_, step)| step.key)
                .ok_or_else(|| "the scene has no steps".to_string())?;
            let busiest = cut
                .steps
                .iter()
                .filter(|step| !step.items.is_empty())
                .map(|step| step.key)
                .max()
                .unwrap_or(0);
            (last, step.key, step.items.is_empty(), busiest)
        };
        if to == last_key {
            return Ok(());
        }
        if to < busiest {
            return Err(format!(
                "a block starts at {}; move or delete it before shortening the scene",
                tl::time_text(busiest)
            ));
        }
        self.edit_bytes("change the scene length", move |src, _| {
            if empty {
                edit::apply(
                    src,
                    &CinematicEdit::StepTime {
                        cutscene: scene,
                        step: last,
                        to,
                    },
                )
            } else {
                tl::add_empty_step(src, scene, to)
            }
        })
    }

    /// The current form values of a block, read from its action.
    fn form_values_of(&self, slot: Slot) -> Vec<(String, String)> {
        let Some(item) = self.slot_item(slot) else {
            return Vec::new();
        };
        let Some(kind) = palette::kind(&item.name) else {
            return Vec::new();
        };
        kind.fields
            .iter()
            .filter_map(|field| {
                let arg = item.arg(field.name)?;
                Some((field.name.to_string(), value_text(&arg.value)))
            })
            .collect()
    }

    /// Fill the settings form from the block at `slot`.
    pub(super) fn load_form(&mut self, slot: Slot) {
        self.author.form = self.form_values_of(slot);
        self.author.form_time = self
            .slot_time(slot)
            .map(|gd| number_text(f64::from(gd) / 10.0))
            .unwrap_or_default();
        self.author.form_error = None;
        self.author.pending_speech = None;
        self.author.form_slot = Some(slot);
    }

    /// Create a new, empty cutscene for `platform` in the mod and open it.
    ///
    /// The creation begins a new script, so the authoring stacks it would strand are cleared
    /// (there is no "before" bytes to undo back to, and the default camera is not an edit the user
    /// made). The project History drops its Cutscenes steps at the same moment, through
    /// [`CinematicState::creation_serial`], and the hook stays quiet while the default camera is
    /// written.
    pub fn new_cutscene(&mut self, platform: u32, title: &str) -> Result<(), String> {
        self.author.quiet = true;
        let result = self.create_cutscene(platform, title);
        self.author.quiet = false;
        result
    }

    /// [`CinematicState::new_cutscene`] with the hook quiet (the wrapper owns that flag).
    fn create_cutscene(&mut self, platform: u32, title: &str) -> Result<(), String> {
        let mod_dir = self.mod_path().ok_or_else(|| {
            "the project has no mod folder; a new cutscene is written into it".to_string()
        })?;
        if self.lua_root.as_os_str().is_empty() {
            return Err("load the install first".to_string());
        }
        let made = writer::new_cutscene(&self.lua_root, &mod_dir, platform, title)?;
        self.creation = self.creation.wrapping_add(1);
        if !self
            .files
            .iter()
            .any(|file| file.platform == platform && file.name == made.file_name)
        {
            self.files.push(ScriptFile {
                platform,
                name: made.file_name.clone(),
                cutscenes: 1,
            });
            self.files
                .sort_by(|a, b| (a.platform, &a.name).cmp(&(b.platform, &b.name)));
        }
        self.author.undo.clear();
        self.author.redo.clear();
        self.open_script(platform, &made.file_name)?;
        self.author.extra_rows = vec![
            TrackKind::Camera,
            TrackKind::Actor(0),
            TrackKind::Text,
            TrackKind::Effect,
            TrackKind::Sound,
            TrackKind::Event,
        ];
        self.author.panel = Panel::Blocks;
        // A scene is never left looking at nothing: it gets a default camera.
        let camera = self.new_camera(3.0);
        self.author.undo.clear();
        self.author.redo.clear();
        if let Err(error) = camera {
            self.notice = Some((
                true,
                format!("the scene was created but not its camera: {error}"),
            ));
            return Ok(());
        }
        self.notice = Some((
            false,
            format!(
                "new cutscene \"{}\" in {} (registered in {})",
                title.trim(),
                made.script.display(),
                made.registry.display()
            ),
        ));
        Ok(())
    }

    /// Find the camera programs the map's other scripts define (once; the lists are long).
    pub(super) fn load_borrowable(&mut self) {
        if self.author.borrow_loaded {
            return;
        }
        self.author.borrow_loaded = true;
        let Some((platform, own)) = self.open.clone() else {
            return;
        };
        let files: Vec<ScriptFile> = self
            .files
            .iter()
            .filter(|file| file.platform == platform && file.name != own)
            .cloned()
            .collect();
        let mut found = Vec::new();
        for file in files {
            let Some(bytes) = crate::staged::read(&self.read_path(file.platform, &file.name))
            else {
                continue;
            };
            for (name, program) in parse::programs(&bytes) {
                if !program.long || program.flights.is_empty() {
                    continue;
                }
                found.push(Borrowable {
                    file: file.name.clone(),
                    program: name,
                    text: program.text.clone(),
                    seconds: number_text((program.duration() * 10.0).round() / 10.0),
                });
            }
        }
        self.author.borrowable = found;
    }

    /// Copy a camera program (its text, with the spline files it names) into the open script,
    /// defined in front of the scene, under a name the script does not use yet.
    pub fn add_camera_program(&mut self, base: &str, text: &str) -> Result<String, String> {
        let mut name = base.to_string();
        let mut n = 2;
        while self.programs.contains_key(&name) {
            name = format!("{base}{n}");
            n += 1;
        }
        let owned = name.clone();
        let text = text.to_string();
        self.edit_bytes("copy in a camera program", move |src, scene| {
            tl::add_program(src, scene, &owned, &text)
        })?;
        Ok(name)
    }

    /// Open the speech lookup for the current install and mod folder (once).
    fn ensure_speech(&mut self) {
        let key = format!("{}|{}", self.install.trim(), self.mod_dir.trim());
        if self.author.speech.key == key && self.author.speech.source.is_some() {
            return;
        }
        let source = super::super::audio::Source::open(
            Path::new(self.install.trim()),
            self.mod_path().as_deref(),
        );
        self.author.speech = SpeechLookup {
            key,
            source: Some(source),
            found: BTreeMap::new(),
            files: None,
        };
    }

    /// The speech file a line's tag finds (mod -> loose -> paks, case-insensitive), by the same
    /// lookup the player plays from: its virtual name, or `None`.
    pub(super) fn speech_found(&mut self, speaker: u32, tag: &str) -> Option<String> {
        if tag.trim().is_empty() {
            return None;
        }
        self.ensure_speech();
        let key = (speaker, tag.trim().to_string());
        if let Some(hit) = self.author.speech.found.get(&key) {
            return hit.clone();
        }
        let hit = self
            .author
            .speech
            .source
            .as_ref()
            .and_then(|source| source.find(speaker, tag.trim()))
            .map(|(name, _)| name);
        self.author.speech.found.insert(key, hit.clone());
        hit
    }

    /// Every speech file that exists (for the picker); listed once.
    pub(super) fn speech_files(&mut self) -> Vec<String> {
        self.ensure_speech();
        if self.author.speech.files.is_none() {
            let files = self
                .author
                .speech
                .source
                .as_ref()
                .map(super::super::audio::Source::speech_files)
                .unwrap_or_default();
            self.author.speech.files = Some(files);
        }
        self.author.speech.files.clone().unwrap_or_default()
    }

    /// Import a recording as a line's speech file: `sound/speech/<stem>.mp3` in the mod
    /// ([`super::super::audio::import_recording`]), where `tag` names the stem (empty: the file's
    /// own name). A take the mod already holds is refused unless `overwrite` is set, so the panel
    /// can ask first. The speech lookup forgets what it cached, so the new file is seen on the
    /// next frame.
    pub fn import_speech(
        &mut self,
        path: &Path,
        tag: &str,
        overwrite: bool,
    ) -> Result<super::super::audio::Imported, String> {
        let mod_dir = self.mod_path().ok_or_else(|| {
            "the project has no mod folder; a recording is written into it".to_string()
        })?;
        let imported = super::super::audio::import_recording(&mod_dir, path, tag, overwrite)?;
        self.author.speech.found.clear();
        self.author.speech.files = None;
        Ok(imported)
    }

    /// Whether the mod already holds the speech file a tag names (the panel asks before
    /// replacing it).
    pub fn speech_exists(&self, tag: &str) -> bool {
        let Ok(target) = super::super::audio::speech_target(tag) else {
            return false;
        };
        self.mod_path()
            .is_some_and(|mod_dir| crate::staged::is_file(&mod_dir.join(target)))
    }

    /// Where a default camera looks: the first placed actor, else the middle of the map.
    pub(super) fn camera_target(&self) -> [f64; 3] {
        let stage = self.player.stage();
        if let Some(anchor) = stage
            .actors
            .iter()
            .find_map(|actor| stage.anchor(actor.npc, 0.0))
        {
            return anchor;
        }
        let cell = 128u16;
        let unit = f64::from(sf_render::std_camera::CELL_SIZE);
        [
            f64::from(cell) * unit,
            f64::from(cell) * unit,
            f64::from(stage.ground(cell, cell).unwrap_or(0.0)),
        ]
    }

    /// Create a camera for the open scene: a four-point spline circling the target, its program
    /// (defined in front of the scene) and a camera block at 0 s. The spline file is written
    /// into the mod beside the script (CUTSCENE-01-21/22); the scene is never left looking at
    /// nothing. Returns the program's name.
    pub fn new_camera(&mut self, seconds: f64) -> Result<String, String> {
        if !seconds.is_finite() || seconds <= 0.0 {
            return Err("the camera flight must last more than zero seconds".to_string());
        }
        let (platform, _) = self
            .open
            .clone()
            .ok_or_else(|| "open a cutscene script first".to_string())?;
        let mod_dir = self.mod_path().ok_or_else(|| {
            "the project has no mod folder; a camera is written into it".to_string()
        })?;
        let title = self
            .timeline
            .as_ref()
            .map(|timeline| timeline.name.clone())
            .unwrap_or_default();
        let file_name = writer::file_name_for(&title);
        let stem = file_name
            .trim_start_matches("n0_Cutscene")
            .trim_end_matches(".lua")
            .to_string();
        let mut n = 1;
        let (name, reference) = loop {
            let name = if n == 1 {
                format!("Camera{stem}")
            } else {
                format!("Camera{stem}{n}")
            };
            let reference = format!("script\\p{platform}\\n0_{name}.lua");
            let taken = self.programs.contains_key(&name)
                || super::super::spline::resolve(&self.lua_root, &reference).is_some()
                || super::super::spline::resolve(&mod_dir, &reference).is_some();
            if !taken {
                break (name, reference);
            }
            n += 1;
        };
        let [tx, ty, tz] = self.camera_target();
        let spline =
            super::super::spline::parse(default_spline_text([tx, ty, tz], seconds).as_bytes())
                .map_err(|error| format!("the default camera does not read: {error}"))?;
        let spline_file =
            super::super::spline::write_new(&self.lua_root, &mod_dir, &reference, &spline)?;
        // The program's snapshot owns the file: undoing the program deletes it (a redo writes it
        // back), so a cancelled camera leaves nothing in the mod.
        self.author.pending_created = vec![spline_file.clone()];
        let text = format!(
            "\n  \tCamera:ScriptReset()\n  \tCamera:ScriptAddSpline(0,{},1,{})\n   \tCamera:ScriptStart()\n",
            number_text(seconds),
            writer::quoted(&reference)
        );
        let made = match self.add_camera_program(&name, &text) {
            Ok(made) => made,
            Err(error) => {
                self.author.pending_created.clear();
                let _ = crate::staged::remove(&spline_file);
                return Err(error);
            }
        };
        self.author.pending_created.clear();
        self.add_block_with("ExecuteCameraScript", TrackKind::Camera, 0, Some(&made))?;
        Ok(made)
    }

    /// Replace the scene's start trigger with these conditions (none: it starts with the map).
    pub fn set_trigger(
        &mut self,
        conditions: &[(String, Vec<(String, String)>)],
    ) -> Result<(), String> {
        let mut lines = Vec::new();
        for (name, values) in conditions {
            let kind =
                palette::trigger(name).ok_or_else(|| format!("no start trigger called {name}"))?;
            lines.push(palette::build(kind, values)?.render());
        }
        let label = if lines.is_empty() {
            "start the scene with the map".to_string()
        } else {
            "change the start trigger".to_string()
        };
        self.edit_bytes(&label, |src, scene| {
            tl::set_begin_conditions(src, scene, &lines)
        })
    }

    /// Set one start condition and leave the scene's other conditions alone: the condition of the
    /// same kind is replaced in place (the first one, when several share the kind), a new kind is
    /// appended.
    pub fn set_trigger_condition(
        &mut self,
        name: &str,
        values: &[(String, String)],
    ) -> Result<(), String> {
        let kind =
            palette::trigger(name).ok_or_else(|| format!("no start trigger called {name}"))?;
        let rendered = palette::build(kind, values)?.render();
        let names: Vec<String> = self
            .cutscenes
            .get(self.scene)
            .map(|scene| {
                scene
                    .begin_conditions
                    .iter()
                    .map(|item| item.name.clone())
                    .collect()
            })
            .unwrap_or_default();
        let mut lines = self.trigger_lines();
        match names
            .iter()
            .position(|have| have.eq_ignore_ascii_case(kind.name))
            .filter(|at| *at < lines.len())
        {
            Some(at) => {
                if let Some(slot) = lines.get_mut(at) {
                    *slot = rendered;
                }
            }
            None => lines.push(rendered),
        }
        self.edit_bytes("change the start trigger", |src, scene| {
            tl::set_begin_conditions(src, scene, &lines)
        })
    }

    /// The conditions the open scene starts on, as the script spells them.
    pub fn trigger_lines(&self) -> Vec<String> {
        let Some(scene) = self.cutscenes.get(self.scene) else {
            return Vec::new();
        };
        let Some(src) = &self.source else {
            return Vec::new();
        };
        scene
            .begin_conditions
            .iter()
            .filter_map(|item| src.get(item.span.start..item.span.end))
            .map(|bytes| encoding_rs::WINDOWS_1252.decode(bytes).0.into_owned())
            .collect()
    }

    /// The rows of the timeline: its tracks, then the rows added by hand.
    pub(super) fn rows(&self) -> Vec<TrackKind> {
        let mut rows: Vec<TrackKind> = self
            .timeline
            .as_ref()
            .map(|timeline| timeline.tracks.iter().map(|track| track.kind).collect())
            .unwrap_or_default();
        for kind in &self.author.extra_rows {
            if !rows.contains(kind) {
                rows.push(*kind);
            }
        }
        rows
    }

    /// Add an empty row (an actor's, usually) so blocks can be dropped on it.
    pub fn add_row(&mut self, kind: TrackKind) {
        if !self.rows().contains(&kind) {
            self.author.extra_rows.push(kind);
        }
    }

    /// The scripted authoring steps. `Ok(false)` when the word is not an authoring one.
    pub(super) fn author_step(&mut self, key: &str, value: &str) -> Result<bool, String> {
        match key {
            "new" => {
                let (platform, title) = value
                    .split_once(',')
                    .ok_or_else(|| "new needs PLATFORM,Title".to_string())?;
                let platform = platform
                    .trim()
                    .trim_start_matches(['p', 'P'])
                    .parse::<u32>()
                    .map_err(|_| format!("`{platform}` is not a platform number"))?;
                self.new_cutscene(platform, title)?;
            }
            "add" => {
                let mut parts = value.splitn(3, ',');
                let kind = parts.next().unwrap_or("").trim();
                let track = parts
                    .next()
                    .ok_or_else(|| "add needs KIND,TRACK,TIME".to_string())?;
                let time = parts
                    .next()
                    .ok_or_else(|| "add needs KIND,TRACK,TIME".to_string())?;
                let seconds = time
                    .trim()
                    .parse::<f64>()
                    .map_err(|_| format!("`{time}` is not a time in seconds"))?;
                if !seconds.is_finite() || seconds < 0.0 {
                    return Err("the time must be zero or more seconds".to_string());
                }
                let kind = palette::kind(kind)
                    .map(|kind| kind.name)
                    .ok_or_else(|| format!("no block called `{kind}`"))?;
                self.add_block(kind, parse_track(track)?, (seconds * 10.0).round() as u32)?;
            }
            "set" => {
                let (field, rest) = value
                    .split_once(',')
                    .ok_or_else(|| "set needs FIELD,VALUE".to_string())?;
                self.set_selected_field(field.trim(), rest.trim())?;
            }
            "delete" => self.delete_selected()?,
            "undo" => self.undo()?,
            "redo" => self.redo()?,
            "row" => {
                let kind = parse_track(value)?;
                self.add_row(kind);
            }
            "length" => {
                let seconds = value
                    .trim()
                    .parse::<f64>()
                    .map_err(|_| format!("`{value}` is not a length in seconds"))?;
                self.set_scene_length(seconds)?;
            }
            "wait" => {
                // wait=SECONDS: an empty step, the shipped scripts' own wait.
                let seconds = value
                    .trim()
                    .parse::<f64>()
                    .map_err(|_| format!("`{value}` is not a time in seconds"))?;
                if !seconds.is_finite() || seconds < 0.0 {
                    return Err("the wait is a time of zero or more seconds".to_string());
                }
                self.add_wait((seconds * 10.0).round() as u32)?;
            }
            "preset" => {
                // preset=NAME,SECONDS[,A[,B[,X,Y]]]
                let parts: Vec<&str> = value.split(',').map(str::trim).collect();
                let name = parts.first().copied().unwrap_or("");
                let index = palette::PRESETS
                    .iter()
                    .position(|preset| preset.label.eq_ignore_ascii_case(name))
                    .ok_or_else(|| format!("no preset called `{name}`"))?;
                let number = |at: usize, default: u32| -> Result<u32, String> {
                    match parts.get(at) {
                        Some(text) if !text.is_empty() => text
                            .parse::<u32>()
                            .map_err(|_| format!("`{text}` is not a number")),
                        _ => Ok(default),
                    }
                };
                let seconds = parts
                    .get(1)
                    .and_then(|text| text.parse::<f64>().ok())
                    .unwrap_or(0.0);
                let actors = [number(2, 0)?, number(3, 1)?];
                let cell = (
                    number(4, 0)?.min(65535) as u16,
                    number(5, 0)?.min(65535) as u16,
                );
                self.add_preset(index, (seconds * 10.0).round() as u32, actors, cell)?;
            }
            "camera" => {
                // camera=new[,SECONDS]
                let mut parts = value.split(',').map(str::trim);
                if parts.next() != Some("new") {
                    return Err("camera needs `new` or `new,SECONDS`".to_string());
                }
                let seconds = match parts.next() {
                    Some(text) if !text.is_empty() => text
                        .parse::<f64>()
                        .map_err(|_| format!("`{text}` is not a length in seconds"))?,
                    _ => self
                        .timeline
                        .as_ref()
                        .map_or(3.0, |timeline| timeline.seconds.max(1.0)),
                };
                self.new_camera(seconds)?;
            }
            "trigger" => {
                // trigger=none | trigger=KIND,Field=Value,...
                let mut parts = value.split(',').map(str::trim);
                let kind = parts.next().unwrap_or("");
                if kind.eq_ignore_ascii_case("none") || kind.is_empty() {
                    self.set_trigger(&[])?;
                } else {
                    let name = palette::trigger(kind)
                        .map(|kind| kind.name.to_string())
                        .ok_or_else(|| format!("no start trigger called `{kind}`"))?;
                    let mut values = Vec::new();
                    for part in parts {
                        let (field, text) = part
                            .split_once('=')
                            .ok_or_else(|| format!("`{part}` is not FIELD=VALUE"))?;
                        values.push((field.trim().to_string(), text.trim().to_string()));
                    }
                    self.set_trigger_condition(&name, &values)?;
                    self.author.trigger_kind = name;
                    self.author.trigger_form = values;
                }
            }
            "search" => self.author.query = value.to_string(),
            "speech" => {
                // speech=FILE[,TAG[,overwrite]]: import a recording as the line's speech file
                // (`sound/speech/<TAG>.mp3`; no TAG: the file's own name). An existing take is
                // replaced only when the third word says so.
                let mut parts = value.splitn(3, ',');
                let file = parts.next().unwrap_or("").trim();
                if file.is_empty() {
                    return Err("speech needs FILE[,TAG[,overwrite]]".to_string());
                }
                let tag = parts.next().unwrap_or("").trim();
                let overwrite = parts.next().unwrap_or("").trim().to_ascii_lowercase();
                let overwrite = match overwrite.as_str() {
                    "" | "0" | "false" | "keep" => false,
                    "overwrite" | "1" | "true" | "replace" => true,
                    other => {
                        return Err(format!(
                            "`{other}` is not an overwrite word (overwrite or keep)"
                        ))
                    }
                };
                self.import_speech(std::path::Path::new(file), tag, overwrite)?;
            }

            "panel" => {
                self.author.panel = if value.eq_ignore_ascii_case("settings") {
                    Panel::Settings
                } else {
                    Panel::Blocks
                };
            }
            "snap" => self.author.snap = !value.eq_ignore_ascii_case("off"),
            _ => return Ok(false),
        }
        Ok(true)
    }
}

/// The text of a default camera spline (CUTSCENE-01-22 shape): four points circling `target` at
/// 7 units and 3.5 above the ground, each looking at the target 1.2 above the ground, spaced over
/// `seconds`.
fn default_spline_text(target: [f64; 3], seconds: f64) -> String {
    let n = number_text;
    let mut text =
        String::from("   Camera:MotionSpline_Reset()\n   Camera:MotionSpline_SetBehaviour( 0 )\n");
    for i in 0..4 {
        let angle = f64::from(i) * std::f64::consts::FRAC_PI_2;
        text.push_str(&format!(
            "   Camera:MotionSpline_AddSplinePoint( {} , {} , {} , {} , [[ Camera:ScriptSplineLookAtPosition( {} , {} , {} ) ]] )\n",
            n((target[0] + 7.0 * angle.cos()).round()),
            n((target[1] + 7.0 * angle.sin()).round()),
            n((target[2] + 3.5).round()),
            n((f64::from(i) * seconds / 3.0 * 10.0).round() / 10.0),
            n(target[0].round()),
            n(target[1].round()),
            n((target[2] + 1.2).round()),
        ));
    }
    text.push_str(&format!(
        "   Camera:MotionSpline_SetMovementLength( {} )\n",
        n(seconds)
    ));
    text
}

/// A script value as the form shows it.
fn value_text(value: &Value) -> String {
    match value {
        Value::Number { value, .. } => number_text(*value),
        Value::Text { text, .. } => text.clone(),
        Value::Bool(true) => "TRUE".to_string(),
        Value::Bool(false) => "FALSE".to_string(),
        Value::Word { name, .. } => name.clone(),
        Value::Other(_) => String::new(),
    }
}

/// Whether a parsed value already holds what a form value would write.
fn value_matches(own: &Value, new: &ValueDoc) -> bool {
    match (own, new) {
        (Value::Number { value, .. }, ValueDoc::Number(other)) => (value - other).abs() < 1e-9,
        (Value::Text { text, .. }, ValueDoc::Text(other)) => text == other,
        (Value::Bool(a), ValueDoc::Bool(b)) => a == b,
        (Value::Word { name, .. }, ValueDoc::Word(other)) => name == other,
        _ => false,
    }
}

// ---------------------------------------------------------------- the right bar

/// The right column: the blocks page or the settings page of the selected block.
pub(super) fn right_bar(ui: &mut egui::Ui, state: &mut CinematicState) {
    // A click on the scene view that was asked for fills in the cell it names.
    if let Some((x, y)) = state.player.take_picked_cell() {
        let target = match state.author.pick_for.take() {
            Some(PickFor::Trigger) => Some(&mut state.author.trigger_form),
            Some(PickFor::Block) => Some(&mut state.author.form),
            None => None,
        };
        if let Some(form) = target {
            for (name, value) in form.iter_mut() {
                if name == "X" {
                    *value = x.to_string();
                } else if name == "Y" {
                    *value = y.to_string();
                }
            }
        }
    }
    ui.horizontal(|ui| {
        ui.selectable_value(&mut state.author.panel, Panel::Blocks, "Blocks")
            .on_hover_text("The block palette: drag a block onto a row of the timeline");
        ui.selectable_value(&mut state.author.panel, Panel::Settings, "Block settings")
            .on_hover_text("Every parameter of the selected block");
    });
    ui.separator();
    match state.author.panel {
        Panel::Blocks => palette_panel(ui, state),
        Panel::Settings => settings_panel(ui, state),
    }
    drag_ghost(ui.ctx());
}

/// A small label that follows the pointer while a block is dragged out of the palette.
fn drag_ghost(ctx: &egui::Context) {
    let Some(armed) = egui::DragAndDrop::payload::<Armed>(ctx) else {
        return;
    };
    let Some(pos) = ctx.pointer_latest_pos() else {
        return;
    };
    let text = match *armed {
        Armed::Kind(name) => palette::kind(name)
            .map(|kind| kind.label.to_string())
            .unwrap_or_default(),
        Armed::Preset(index) => palette::PRESETS
            .get(index)
            .map(|preset| preset.label.to_string())
            .unwrap_or_default(),
        Armed::Wait => "Wait".to_string(),
    };
    #[allow(deprecated)]
    let id = egui::Id::unique("cin_block_ghost");
    egui::Area::new(id)
        .order(egui::Order::Tooltip)
        .fixed_pos(pos + egui::vec2(14.0, 10.0))
        .interactable(false)
        .show(ctx, |ui| {
            egui::Frame::popup(ui.style()).show(ui, |ui| {
                ui.label(RichText::new(text).strong());
            });
        });
}

fn palette_panel(ui: &mut egui::Ui, state: &mut CinematicState) {
    new_cutscene_box(ui, state);
    trigger_box(ui, state);
    ui.add_space(4.0);
    ui.horizontal(|ui| {
        // The one search field (EDAUD-13): the icon, the hint, the clear, Esc clears.
        crate::ui::widgets::search_field(ui, &mut state.author.query, "Find a block");
    });
    if let Some(Armed::Kind(name)) = state.author.armed {
        let label = palette::kind(name).map_or(name, |kind| kind.label);
        ui.colored_label(
            SELECTED,
            format!(
                "\"{label}\" is picked: click a row of the timeline to place it (Esc cancels)."
            ),
        );
    } else if let Some(Armed::Preset(index)) = state.author.armed {
        let label = palette::PRESETS
            .get(index)
            .map_or("preset", |preset| preset.label);
        ui.colored_label(
            SELECTED,
            format!(
                "\"{label}\" is picked: click the timeline where it should start (Esc cancels)."
            ),
        );
    } else if state.author.armed == Some(Armed::Wait) {
        ui.colored_label(
            SELECTED,
            "A wait is picked: click the timeline at the time the scene should stand still \
             (Esc cancels).",
        );
    } else {
        ui.label(
            RichText::new(
                "Drag a block onto a row of the timeline, or click it and then click the row.",
            )
            .small()
            .color(WEAK),
        );
    }
    ui.separator();

    // A wait is not a block: the shipped scripts hold a scene still by a step that has no action
    // at all (a step's key is the wait, CUTSCENE-01-01), so the card places an empty step.
    let wait_armed = state.author.armed == Some(Armed::Wait);
    ui.horizontal(|ui| {
        let text = if wait_armed {
            RichText::new("Wait (an empty step)")
                .strong()
                .color(SELECTED)
        } else {
            RichText::new("Wait (an empty step)")
        };
        let response = ui
            .add(egui::Label::new(text).sense(egui::Sense::click_and_drag()))
            .on_hover_text(
                "Hold the scene still until the next block: drops a step with no action at the \
                 time you click. The shipped cutscenes wait this way, so the original engine \
                 accepts it.",
            );
        if response.drag_started() {
            egui::DragAndDrop::set_payload(ui.ctx(), Armed::Wait);
        }
        if response.clicked() {
            state.author.armed = if wait_armed { None } else { Some(Armed::Wait) };
        }
        if response.hovered() || response.dragged() {
            ui.ctx().set_cursor_icon(egui::CursorIcon::Grab);
        }
    });

    let found = palette::search(&state.author.query);
    if found.is_empty() {
        ui.label(RichText::new("No block matches that.").color(WEAK));
    }
    let searching = !state.author.query.trim().is_empty();
    for group in Group::ALL {
        let blocks: Vec<&'static Kind> = found
            .iter()
            .copied()
            .filter(|kind| kind.group == group)
            .collect();
        if blocks.is_empty() {
            continue;
        }
        let mut header =
            egui::CollapsingHeader::new(format!("{} ({})", group.label(), blocks.len()))
                .id_salt(("cin_group", group.label()))
                .default_open(matches!(
                    group,
                    Group::Camera | Group::Actors | Group::Speech
                ));
        if searching {
            header = header.open(Some(true));
        }
        header.show(ui, |ui| {
            for kind in blocks {
                kind_row(ui, state, kind);
            }
        });
    }

    ui.separator();
    presets_section(ui, state);
    ui.separator();
    camera_programs_section(ui, state);
}

fn kind_row(ui: &mut egui::Ui, state: &mut CinematicState, kind: &'static Kind) {
    let armed = state.author.armed == Some(Armed::Kind(kind.name));
    ui.horizontal(|ui| {
        widgets::swatch(
            ui,
            egui::vec2(8.0, 14.0),
            track_colour(palette::home(kind)),
            None,
            "",
        );
        let text = if armed {
            RichText::new(kind.label).strong().color(SELECTED)
        } else {
            RichText::new(kind.label)
        };
        let response = ui
            .add(egui::Label::new(text).sense(egui::Sense::click_and_drag()))
            .on_hover_text(format!("{}\n\nScript name: {}\nUsed {} time{} in the shipped cutscenes' timed steps and {} in their begin actions.", 
                kind.tip,  kind.name,  kind.steps,  crate::ui::widgets::plural_suffix(kind.steps),  kind.begin
            ));
        if response.drag_started() {
            egui::DragAndDrop::set_payload(ui.ctx(), Armed::Kind(kind.name));
        }
        if response.clicked() {
            state.author.armed = if armed { None } else { Some(Armed::Kind(kind.name)) };
        }
        if response.hovered() || response.dragged() {
            ui.ctx().set_cursor_icon(egui::CursorIcon::Grab);
        }
        ui.label(RichText::new(format!("{}x", kind.steps)).small().color(WEAK));
    });
}

fn presets_section(ui: &mut egui::Ui, state: &mut CinematicState) {
    egui::CollapsingHeader::new(format!("Presets ({})", palette::PRESETS.len()))
        .id_salt("cin_presets")
        .default_open(true)
        .show(ui, |ui| {
            ui.horizontal(|ui| {
                ui.label("Actors");
                for (index, name) in ["A", "B"].iter().enumerate() {
                    ui.label(*name);
                    if let Some(own) = state.author.preset_actors.get_mut(index) {
                        ui.add(
                            crate::ui::widgets::line_edit(own)
                                .desired_width(46.0)
                                .hint_text(if index == 0 { "0" } else { "1" }),
                        )
                        .on_hover_text("An npc id (0 is the avatar). A preset dropped on an actor's row uses that actor as A.");
                    }
                }
            });
            for (index, preset) in palette::PRESETS.iter().enumerate() {
                let armed = state.author.armed == Some(Armed::Preset(index));
                let text = if armed {
                    RichText::new(preset.label).strong().color(SELECTED)
                } else {
                    RichText::new(preset.label)
                };
                let response = ui
                    .add(egui::Label::new(text).sense(egui::Sense::click_and_drag()))
                    .on_hover_text(preset.tip);
                if response.drag_started() {
                    egui::DragAndDrop::set_payload(ui.ctx(), Armed::Preset(index));
                }
                if response.clicked() {
                    state.author.armed = if armed { None } else { Some(Armed::Preset(index)) };
                }
                if response.hovered() {
                    ui.ctx().set_cursor_icon(egui::CursorIcon::Grab);
                }
            }
        });
}

fn camera_programs_section(ui: &mut egui::Ui, state: &mut CinematicState) {
    egui::CollapsingHeader::new("Camera programs on this map")
        .id_salt("cin_borrow")
        .default_open(false)
        .show(ui, |ui| {
            ui.label(
                RichText::new(
                    "A camera block runs a camera program defined in the scene's script. Copy one \
                     of this map's shipped flights in, then use it in a camera block.",
                )
                .small()
                .color(WEAK),
            );
            if ui.button("Find this map's camera programs").clicked() {
                state.author.borrow_loaded = false;
                state.load_borrowable();
            }
            let list = state.author.borrowable.clone();
            let mut copy: Option<Borrowable> = None;
            for entry in &list {
                ui.horizontal(|ui| {
                    ui.label(format!("{} ({} s)", entry.program, entry.seconds))
                        .on_hover_text(format!("defined in {}", entry.file));
                    if ui.small_button("Copy in").clicked() {
                        copy = Some(entry.clone());
                    }
                });
            }
            if let Some(entry) = copy {
                match state.add_camera_program(&entry.program, &entry.text) {
                    Ok(name) => {
                        state.notice = Some((false, format!("copied the camera program as {name}")))
                    }
                    Err(error) => state.notice = Some((true, error)),
                }
            }
        });
}

/// "When the scene starts": the start trigger as a picker of the ways the shipped scripts start a
/// cutscene (their `BeginConditions`), written into the scene's script.
fn trigger_box(ui: &mut egui::Ui, state: &mut CinematicState) {
    if state.open.is_none() || state.cutscenes.is_empty() {
        return;
    }
    egui::CollapsingHeader::new("When the scene starts")
        .id_salt("cin_trigger")
        .default_open(!state.trigger_lines().is_empty())
        .show(ui, |ui| {
            let lines = state.trigger_lines();
            if lines.is_empty() {
                ui.label("It starts when the map starts.");
            } else {
                ui.label(RichText::new("It starts when:").small().color(WEAK));
                for line in &lines {
                    ui.add(egui::Label::new(RichText::new(line.as_str()).small()).wrap());
                }
            }
            let current = state.author.trigger_kind.clone();
            let shown = palette::trigger(&current).map_or("When the map starts", |kind| kind.label);
            let mut picked: Option<&'static Kind> = None;
            let mut none = false;
            widgets::combo(
                ui,
                "cin_trigger_kind",
                shown,
                ComboWidth::Fixed(220.0),
                |ui| {
                    if ui
                        .selectable_label(current.is_empty(), "When the map starts")
                        .clicked()
                    {
                        none = true;
                    }
                    for kind in palette::TRIGGERS {
                        if ui
                            .selectable_label(current == kind.name, kind.label)
                            .on_hover_text(kind.tip)
                            .clicked()
                        {
                            picked = Some(kind);
                        }
                    }
                },
            );
            if none {
                state.author.trigger_kind.clear();
                state.author.trigger_form.clear();
            }
            if let Some(kind) = picked {
                state.author.trigger_kind = kind.name.to_string();
                state.author.trigger_form = palette::defaults(kind, None, None);
                state.author.trigger_error = None;
            }
            let kind = palette::trigger(&state.author.trigger_kind);
            if let Some(kind) = kind {
                ui.label(RichText::new(kind.tip).small().color(WEAK));
                let has_cell = kind
                    .fields
                    .iter()
                    .any(|field| field.kind == FieldKind::CellX);
                for field in kind.fields {
                    if !state
                        .author
                        .trigger_form
                        .iter()
                        .any(|(name, _)| name == field.name)
                    {
                        state
                            .author
                            .trigger_form
                            .push((field.name.to_string(), String::new()));
                    }
                    let Some(entry) = state
                        .author
                        .trigger_form
                        .iter_mut()
                        .find(|(name, _)| name == field.name)
                    else {
                        continue;
                    };
                    ui.horizontal(|ui| {
                        ui.label(field.label);
                        match field.kind {
                            FieldKind::Flag => {
                                let mut on = entry.1.eq_ignore_ascii_case("TRUE");
                                if widgets::checkbox(ui, true, &mut on, "").changed() {
                                    entry.1 = if on { "TRUE" } else { "FALSE" }.to_string();
                                }
                            }
                            FieldKind::Choice(options) if !options.is_empty() => {
                                widgets::combo(
                                    ui,
                                    ("cin_trig_choice", field.name),
                                    &entry.1.clone(),
                                    ComboWidth::Auto,
                                    |ui| {
                                        for option in options {
                                            if ui
                                                .selectable_label(entry.1 == *option, *option)
                                                .clicked()
                                            {
                                                entry.1 = (*option).to_string();
                                            }
                                        }
                                    },
                                );
                            }
                            _ => {
                                ui.add(
                                    crate::ui::widgets::line_edit(&mut entry.1).desired_width(90.0),
                                );
                            }
                        }
                    });
                }
                if has_cell {
                    let armed = state.player.pick_armed()
                        && state.author.pick_for == Some(PickFor::Trigger);
                    if ui
                        .selectable_label(armed, "Pick the cell in the scene view")
                        .on_hover_text(
                            "Click a place in the picture above: its map cell fills in x and y",
                        )
                        .clicked()
                    {
                        if armed {
                            state.player.cancel_pick();
                            state.author.pick_for = None;
                        } else {
                            state.player.arm_pick();
                            state.author.pick_for = Some(PickFor::Trigger);
                        }
                    }
                }
            }
            let enabled = state.can_write_mod();
            let button = ui.add_enabled(enabled, egui::Button::new("Set the start trigger"));
            let button = if enabled {
                button.on_hover_text(
                    "Sets this condition (a condition of the same kind is replaced, the \
                         others stay; undoable). \"Start with the map\" clears them all",
                )
            } else {
                button.on_disabled_hover_text("Choose or create a mod folder first")
            };
            if button.clicked() {
                let result = match palette::trigger(&state.author.trigger_kind) {
                    Some(kind) => {
                        let values = state.author.trigger_form.clone();
                        state.set_trigger_condition(kind.name, &values)
                    }
                    None => state.set_trigger(&[]),
                };
                state.author.trigger_error = result.err();
            }
            if let Some(error) = &state.author.trigger_error {
                ui.add(egui::Label::new(RichText::new(error.as_str()).color(ERROR)).wrap());
            }
        });
}

fn new_cutscene_box(ui: &mut egui::Ui, state: &mut CinematicState) {
    let open_by_default = state.open.is_none();
    egui::CollapsingHeader::new("New cutscene")
        .id_salt("cin_new")
        .default_open(open_by_default)
        .show(ui, |ui| {
            // The platforms a cutscene can belong to: every platform with a cutscene script, plus
            // the campaign table's maps the editor can find - a map only the mod adds is here too
            // (EDT-14).
            let platforms =
                crate::cinematic::view::cutscene_maps(&state.files, state.data.as_ref());
            if state.author.new_platform.is_empty() {
                if let Some((platform, _)) = &state.open {
                    state.author.new_platform = platform.to_string();
                }
            }
            ui.horizontal(|ui| {
                ui.label("Map");
                let title_of = |state: &CinematicState, platform: u32| {
                    let title = state
                        .data
                        .as_ref()
                        .map(|data| data.map_title(platform))
                        .unwrap_or_default();
                    if title.trim().is_empty() {
                        format!("p{platform}")
                    } else {
                        format!("p{platform} · {title}")
                    }
                };
                let shown = state
                    .author
                    .new_platform
                    .trim()
                    .parse::<u32>()
                    .map(|platform| title_of(state, platform))
                    .unwrap_or_else(|_| "choose a map".to_string());
                widgets::combo(ui, "cin_new_platform", &shown, ComboWidth::Fixed(190.0), |ui| {
                        for platform in platforms {
                            let label = title_of(state, platform);
                            if ui
                                .selectable_label(
                                    state.author.new_platform == platform.to_string(),
                                    label,
                                )
                                .clicked()
                            {
                                state.author.new_platform = platform.to_string();
                            }
                        }
                    });
            });
            ui.horizontal(|ui| {
                ui.label("Title");
                ui.add(
                    crate::ui::widgets::line_edit(&mut state.author.new_title)
                        .desired_width(190.0)
                        .hint_text("The big escape"),
                );
            });
            let platform = state.author.new_platform.trim().parse::<u32>().ok();
            let reason = if !state.can_write_mod() {
                Some("Choose or create a mod folder first: a new cutscene is written into it.")
            } else if platform.is_none() {
                Some("Choose the map the cutscene belongs to.")
            } else if state.author.new_title.trim().is_empty() {
                Some("Give the cutscene a title.")
            } else {
                None
            };
            let create = ui.add_enabled(reason.is_none(), egui::Button::new("Create cutscene"));
            let create = match reason {
                Some(text) => create.on_disabled_hover_text(text),
                None => create.on_hover_text(
                    "Writes script/p<map>/n0_Cutscene<Title>.lua into the mod and registers it in the map's n0.lua. The scene starts when the map starts and lasts three seconds; add blocks to fill it.",
                ),
            };
            if create.clicked() {
                if let Some(platform) = platform {
                    let title = state.author.new_title.clone();
                    match state.new_cutscene(platform, &title) {
                        Ok(()) => state.author.new_title.clear(),
                        Err(error) => state.notice = Some((true, error)),
                    }
                }
            }
        });
}

impl CinematicState {
    /// Whether a mod folder is set (a new cutscene or an edit has somewhere to be written).
    pub(super) fn can_write_mod(&self) -> bool {
        self.mod_path().is_some()
    }
}

// ---------------------------------------------------------------- the settings page

fn settings_panel(ui: &mut egui::Ui, state: &mut CinematicState) {
    let slots = state.selected_slots();
    let Some(slot) = slots.first().copied() else {
        ui.label("Select a block on the timeline to change its settings, or add one from the Blocks page.");
        return;
    };
    if state.author.form_slot != Some(slot) {
        state.load_form(slot);
    }
    let Some(item) = state.slot_item(slot).cloned() else {
        ui.label("The selected block is gone.");
        return;
    };
    if slots.len() > 1 {
        ui.label(
            RichText::new(format!(
                "{} blocks selected; the first is shown.",
                slots.len()
            ))
            .small()
            .color(WEAK),
        );
    }
    let Some(kind) = palette::kind(&item.name) else {
        ui.heading(item.name.as_str());
        ui.label(
            RichText::new(
                "The editor has no form for this action; it is kept exactly as the script has it. \
                 Move and delete still work.",
            )
            .color(WEAK),
        );
        script_details(ui, state);
        return;
    };
    ui.heading(kind.label);
    ui.label(RichText::new(kind.tip).small().color(WEAK));
    ui.add_space(4.0);

    // The time.
    ui.horizontal(|ui| {
        ui.label("Starts at (s)");
        let response =
            ui.add(crate::ui::widgets::line_edit(&mut state.author.form_time).desired_width(60.0));
        if response.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter)) {
            match state.author.form_time.trim().parse::<f64>() {
                Ok(seconds) => {
                    if let Err(error) = state.set_block_time(slot, seconds) {
                        state.author.form_error = Some(error);
                    }
                }
                Err(_) => {
                    state.author.form_error =
                        Some("the time must be a number of seconds".to_string())
                }
            }
        }
        response
            .on_hover_text("Seconds from the start of the scene. Press Enter to move the block.");
    });

    let cast: Vec<u32> = {
        let mut cast: Vec<u32> = state.player.stage().cast.clone();
        for actor in &state.player.stage().actors {
            if !cast.contains(&actor.npc) {
                cast.push(actor.npc);
            }
        }
        for row in state.rows() {
            if let TrackKind::Actor(npc) = row {
                if !cast.contains(&npc) {
                    cast.push(npc);
                }
            }
        }
        cast.retain(|npc| *npc != 0);
        cast.sort_unstable();
        cast.dedup();
        cast
    };
    let program_choices: Vec<(String, String)> = state
        .programs
        .iter()
        .map(|(name, program)| {
            (
                name.clone(),
                format!("{name} ({:.1} s)", program.duration()),
            )
        })
        .collect();
    let mut names = state.author.npc_names.clone();
    for npc in std::iter::once(&0u32).chain(cast.iter()) {
        names.insert(*npc, state.player.speaker_name(*npc));
    }
    let playhead = state.player.time();
    let mut apply = false;
    let mut take_cell: Option<(u16, u16)> = None;
    let has_cell = kind
        .fields
        .iter()
        .any(|field| field.kind == FieldKind::CellX)
        && kind
            .fields
            .iter()
            .any(|field| field.kind == FieldKind::CellY);

    for field in kind.fields {
        let Some(position) = state
            .author
            .form
            .iter()
            .position(|(name, _)| name.eq_ignore_ascii_case(field.name))
        else {
            // A parameter the action does not have yet: shown empty, written when filled in.
            state
                .author
                .form
                .push((field.name.to_string(), String::new()));
            continue;
        };
        let Some(entry) = state.author.form.get_mut(position) else {
            continue;
        };
        let value = &mut entry.1;
        ui.horizontal_wrapped(|ui| {
            ui.label(if field.required {
                field.label.to_string()
            } else {
                format!("{} (optional)", field.label)
            })
            .on_hover_text(format!("script parameter {}", field.name));
            match field.kind {
                FieldKind::Actor => {
                    let response = ui.add(crate::ui::widgets::line_edit(value).desired_width(54.0));
                    if response.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter)) {
                        apply = true;
                    }
                    let shown = value
                        .trim()
                        .parse::<u32>()
                        .map_or_else(|_| "pick…".to_string(), |npc| npc_label(&names, npc));
                    widgets::combo(
                        ui,
                        ("cin_actor", field.name),
                        &shown,
                        ComboWidth::Fixed(130.0),
                        |ui| {
                            if ui
                                .selectable_label(false, name_only(&names, 0))
                                .on_hover_text("npc id 0")
                                .clicked()
                            {
                                *value = "0".to_string();
                            }
                            for npc in &cast {
                                if ui
                                    .selectable_label(false, npc_label(&names, *npc))
                                    .clicked()
                                {
                                    *value = npc.to_string();
                                }
                            }
                        },
                    );
                }
                FieldKind::Number | FieldKind::CellX | FieldKind::CellY => {
                    let response = ui.add(crate::ui::widgets::line_edit(value).desired_width(80.0));
                    if response.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter)) {
                        apply = true;
                    }
                    if field.name == "Length" {
                        if let Ok(ms) = value.trim().parse::<f64>() {
                            ui.label(
                                RichText::new(format!("= {} s", number_text(ms / 1000.0)))
                                    .small()
                                    .color(WEAK),
                            );
                        }
                    }
                }
                FieldKind::Text if field.name == "String" => {
                    // A spoken line can run long and hold line breaks: a wrapping box that grows
                    // with the text. Enter breaks the line; leaving the box or Ctrl+Enter applies.
                    let response = ui.add(
                        egui::TextEdit::multiline(value)
                            .desired_width(220.0)
                            .desired_rows(2),
                    );
                    let ctrl_enter =
                        ui.input(|i| i.modifiers.command && i.key_pressed(egui::Key::Enter));
                    if response.lost_focus() || (response.has_focus() && ctrl_enter) {
                        apply = true;
                    }
                }
                FieldKind::Text => {
                    let response =
                        ui.add(crate::ui::widgets::line_edit(value).desired_width(150.0));
                    if response.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter)) {
                        apply = true;
                    }
                }
                FieldKind::Choice(options) => {
                    let response =
                        ui.add(crate::ui::widgets::line_edit(value).desired_width(110.0));
                    if response.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter)) {
                        apply = true;
                    }
                    if !options.is_empty() {
                        widgets::combo(
                            ui,
                            ("cin_choice", field.name),
                            "pick",
                            ComboWidth::Auto,
                            |ui| {
                                for option in options {
                                    if ui.selectable_label(value == option, *option).clicked() {
                                        *value = (*option).to_string();
                                    }
                                }
                            },
                        );
                    }
                }
                FieldKind::Flag => {
                    let mut on = value.eq_ignore_ascii_case("TRUE");
                    if widgets::checkbox(ui, true, &mut on, "").changed() {
                        *value = if on { "TRUE" } else { "FALSE" }.to_string();
                    }
                }
                FieldKind::Program => {
                    widgets::combo(
                        ui,
                        "cin_program",
                        &if value.is_empty() {
                            "choose a program".to_string()
                        } else {
                            value.clone()
                        },
                        ComboWidth::Fixed(200.0),
                        |ui| {
                            for (name, label) in &program_choices {
                                if ui.selectable_label(value == name, label).clicked() {
                                    *value = name.clone();
                                }
                            }
                        },
                    );
                }
            }
        });
    }

    if has_cell {
        ui.horizontal_wrapped(|ui| {
            let armed = state.player.pick_armed() && state.author.pick_for == Some(PickFor::Block);
            if ui
                .selectable_label(armed, "Pick in the scene view")
                .on_hover_text(
                    "Click a place in the picture above: its map cell fills in the x and y",
                )
                .clicked()
            {
                if armed {
                    state.player.cancel_pick();
                    state.author.pick_for = None;
                } else {
                    state.player.arm_pick();
                    state.author.pick_for = Some(PickFor::Block);
                }
            }
            ui.label("or take it from");
            widgets::combo(
                ui,
                "cin_take_cell",
                "an actor at the playhead",
                ComboWidth::Auto,
                |ui| {
                    for npc in std::iter::once(&0u32).chain(cast.iter()) {
                        let at = state.player.stage().cell_at(*npc, playhead);
                        let label = match at {
                            Some((x, y)) => format!("{} · cell {x}, {y}", npc_label(&names, *npc)),
                            None => format!("{} · not on the map", npc_label(&names, *npc)),
                        };
                        if ui
                            .add_enabled(at.is_some(), egui::Button::new(label))
                            .clicked()
                        {
                            take_cell = at;
                        }
                    }
                },
            );
        })
        .response
        .on_hover_text(
            "Moves the cell to where the chosen actor stands at the scene view's playhead",
        );
    }
    if let Some((x, y)) = take_cell {
        for (name, value) in &mut state.author.form {
            if name == "X" {
                *value = x.to_string();
            } else if name == "Y" {
                *value = y.to_string();
            }
        }
    }

    // A line: its text in the chosen language and whether a speech file is found.
    if kind.name == "CutSceneSay" {
        say_extras(ui, state, &item);
    }
    if kind.name == "ExecuteCameraScript" {
        ui.add(
            egui::Label::new(
                RichText::new("The flight's points - position, time, look-at - are edited below; \"Add camera point here\" in the scene view adds one from the current view (use Free fly to frame it).")
                    .small()
                    .color(WEAK),
            )
            .wrap(),
        );
        if ui
            .button("New camera for this scene")
            .on_hover_text("Adds a camera program with a four-point spline around the first actor (or the map's middle) and a camera block at 0 s")
            .clicked()
        {
            let seconds = state.timeline.as_ref().map_or(3.0, |timeline| timeline.seconds.max(1.0));
            if let Err(error) = state.new_camera(seconds) {
                state.author.form_error = Some(error);
            }
        }
    }

    if let Some(error) = &state.author.form_error {
        ui.colored_label(ERROR, error.as_str());
    }
    ui.horizontal(|ui| {
        if ui
            .button("Apply")
            .on_hover_text("Write these settings into the cutscene script (undoable)")
            .clicked()
        {
            apply = true;
        }
        if ui
            .button("Revert")
            .on_hover_text("Forget the unsaved changes in this form")
            .clicked()
        {
            state.load_form(slot);
        }
        if ui.button("Delete block").clicked() {
            match state.delete_blocks(&[slot]) {
                Ok(()) => state.author.panel = Panel::Blocks,
                Err(error) => state.author.form_error = Some(error),
            }
        }
    });
    if apply {
        let values = state.author.form.clone();
        match state.set_block_values(slot, &values) {
            Ok(()) => {
                state.author.form_error = None;
                state.load_form(slot);
            }
            Err(error) => state.author.form_error = Some(error),
        }
    }
    script_details(ui, state);
}

fn say_extras(ui: &mut egui::Ui, state: &mut CinematicState, item: &parse::Item) {
    // The form's own values, so the line is judged as typed, not as last written.
    let form_value = |state: &CinematicState, name: &str| {
        state
            .author
            .form
            .iter()
            .find(|(own, _)| own.eq_ignore_ascii_case(name))
            .map(|(_, value)| value.trim().to_string())
    };
    let tag =
        form_value(state, "Tag").unwrap_or_else(|| item.text("Tag").unwrap_or("").to_string());
    let fallback = form_value(state, "String")
        .unwrap_or_else(|| item.text("String").unwrap_or("").to_string());
    let speaker = form_value(state, "NpcId")
        .and_then(|text| text.parse::<u32>().ok())
        .or_else(|| item.number("NpcId").map(|npc| npc.max(0.0) as u32))
        .unwrap_or(0);
    let languages = state
        .data
        .as_ref()
        .map(crate::campaign::data::CampaignData::languages)
        .unwrap_or_default();
    if !languages.is_empty() {
        ui.horizontal(|ui| {
            ui.label("Language");
            widgets::combo(
                ui,
                "cin_say_language",
                &language_label(state.language),
                ComboWidth::Auto,
                |ui| {
                    for language in languages {
                        if ui
                            .selectable_label(language == state.language, language_label(language))
                            .clicked()
                        {
                            state.language = language;
                        }
                    }
                },
            );
        });
    }
    let shown = match &state.data {
        Some(data) if !tag.is_empty() => data.tag_text(&tag, state.language, &fallback),
        _ => fallback,
    };
    if !shown.trim().is_empty() {
        ui.add(egui::Label::new(RichText::new(format!("\"{shown}\"")).italics()).wrap());
    }
    if tag.is_empty() {
        ui.add(
            egui::Label::new(
                RichText::new("No text tag: the line shows the text above and has no speech file.")
                    .small()
                    .color(WEAK),
            )
            .wrap(),
        );
    } else if let Some(name) = state.speech_found(speaker, &tag) {
        ui.horizontal_wrapped(|ui| {
            ui.add(
                egui::Label::new(RichText::new(format!("speech file found: {name}")).color(OK))
                    .wrap(),
            );
            if ui
                .small_button("Listen")
                .on_hover_text("Play this speech file through the audio device")
                .clicked()
            {
                state.author.listen = Some(name.clone());
            }
        });
    } else {
        ui.add(
            egui::Label::new(
                RichText::new(
                    "No speech file is found for this tag; the line is shown as a subtitle only.",
                )
                .small()
                .color(WEAK),
            )
            .wrap(),
        );
    }
    // The picker: every speech file that exists, filtered by what is typed.
    egui::CollapsingHeader::new("Pick a speech file")
        .id_salt("cin_speech_picker")
        .default_open(false)
        .show(ui, |ui| {
            crate::ui::widgets::search_field(
                ui,
                &mut state.author.speech_filter,
                "Filter, e.g. rohen",
            );
            let filter = state.author.speech_filter.trim().to_string();
            let files = state.speech_files();
            let mut chosen: Option<String> = None;
            let mut listen: Option<String> = None;
            egui::ScrollArea::vertical()
                .id_salt("cin_speech_list")
                .max_height(150.0)
                .show(ui, |ui| {
                    for name in files
                        .iter()
                        .filter(|name| {
                            filter.is_empty() || crate::ui::widgets::search_matches(&filter, name)
                        })
                        .take(200)
                    {
                        let stem = name
                            .rsplit('/')
                            .next()
                            .unwrap_or(name)
                            .trim_end_matches(".mp3")
                            .to_string();
                        ui.horizontal(|ui| {
                            if ui
                                .small_button("Listen")
                                .on_hover_text("Play this speech file through the audio device")
                                .clicked()
                            {
                                listen = Some(name.clone());
                            }
                            if ui
                                .selectable_label(stem.eq_ignore_ascii_case(&tag), &stem)
                                .on_hover_text(name.as_str())
                                .clicked()
                            {
                                chosen = Some(stem);
                            }
                        });
                    }
                });
            if listen.is_some() {
                state.author.listen = listen;
            }
            ui.label(
                RichText::new(format!(
                    "{} speech file{}",
                    files.len(),
                    crate::ui::widgets::plural_suffix(files.len())
                ))
                .small()
                .color(WEAK),
            );
            if let Some(stem) = chosen {
                if let Some(entry) = state
                    .author
                    .form
                    .iter_mut()
                    .find(|(name, _)| name.eq_ignore_ascii_case("Tag"))
                {
                    entry.1 = stem;
                } else {
                    state.author.form.push(("Tag".to_string(), stem));
                }
            }
        });
    // A recording the mod does not have yet: imported under this line's tag (the engine plays
    // `sound/speech/<tag>.mp3`, and an avatar's sex bank first - `bank_dir` names it).
    ui.horizontal(|ui| {
        if widgets::browse_button(
            ui,
            "Import a recording…",
            &format!(
                "Copy an MP3 into the mod as sound/speech/<tag>.mp3 ({} is tried first for the \
                 avatar, then sound/speech); the tag below becomes its name",
                super::super::audio::bank_dir(speaker)
            ),
        )
        .clicked()
        {
            if let Some(chosen) = crate::ui::dialog::browse(
                crate::ui::dialog::Pick::File(crate::ui::dialog::SPEECH),
                "",
            ) {
                // A take the mod already holds is never replaced without this question.
                if state.speech_exists(&tag) {
                    state.author.pending_speech = Some((PathBuf::from(chosen), tag.clone()));
                } else {
                    match state.import_speech(std::path::Path::new(&chosen), &tag, false) {
                        Ok(imported) => take_imported(state, imported),
                        Err(error) => state.note_error(error),
                    }
                }
            }
        }
        ui.label(
            RichText::new("MP3 only: the engine looks for `<bank>/<tag>.mp3`.")
                .small()
                .color(WEAK),
        );
    });
    if let Some((path, pending_tag)) = state.author.pending_speech.clone() {
        let target = super::super::audio::speech_target(&pending_tag)
            .unwrap_or_else(|_| "sound/speech/<tag>.mp3".to_string());
        ui.horizontal_wrapped(|ui| {
            ui.colored_label(
                ui.visuals().warn_fg_color,
                format!("{target} is already in this mod. Replace that take?"),
            );
            if ui.button("Replace it").clicked() {
                state.author.pending_speech = None;
                match state.import_speech(&path, &pending_tag, true) {
                    Ok(imported) => take_imported(state, imported),
                    Err(error) => state.note_error(error),
                }
            }
            if ui.button("Keep the old take").clicked() {
                state.author.pending_speech = None;
            }
        });
    }
}

/// Say what a speech import wrote, and point the line's `Tag` at it.
fn take_imported(state: &mut CinematicState, imported: super::super::audio::Imported) {
    state.notice = Some((
        false,
        format!(
            "wrote {} ({}); the line's tag is now `{}`",
            imported.target,
            imported.info.line(),
            imported.tag
        ),
    ));
    if let Some(entry) = state
        .author
        .form
        .iter_mut()
        .find(|(name, _)| name.eq_ignore_ascii_case("Tag"))
    {
        entry.1 = imported.tag;
    } else {
        state.author.form.push(("Tag".to_string(), imported.tag));
    }
}
fn script_details(ui: &mut egui::Ui, state: &mut CinematicState) {
    ui.add_space(6.0);
    let camera_selected = state
        .selected_slots()
        .first()
        .and_then(|slot| state.slot_item(*slot))
        .is_some_and(|item| item.name.eq_ignore_ascii_case("ExecuteCameraScript"));
    egui::CollapsingHeader::new("Script details and flight editing")
        .id_salt("cin_script_details")
        .default_open(camera_selected)
        .show(ui, |ui| detail_panel(ui, state));
}

// ---------------------------------------------------------------- the timeline

/// One block as drawn: where it is and what it is.
struct BlockView {
    row: usize,
    index: usize,
    slot: Slot,
    time: u32,
    rect: egui::Rect,
    resizable: bool,
    name: String,
    label: String,
    /// The label as the model writes it (with npc ids), for the tooltip.
    raw: String,
}

/// The middle column: the timeline with its toolbar, blocks, drag, resize and drops.
pub(super) fn timeline_panel(ui: &mut egui::Ui, state: &mut CinematicState) {
    let Some(timeline) = state.timeline.clone() else {
        ui.label("Select a cutscene on the left, or create one from the Blocks page.");
        return;
    };
    let rows = state.rows();
    let steps: Vec<u32> = state
        .cutscenes
        .get(state.scene)
        .map(|scene| scene.steps.iter().map(|step| step.key).collect())
        .unwrap_or_default();
    toolbar(ui, state, timeline.seconds);

    let total = (state.player.duration() as f32).max(0.1);
    let view_w = (ui.available_width() - LABEL_W).max(120.0);
    let zoom = if state.zoom > 0.0 {
        state.zoom
    } else {
        (view_w / total).clamp(3.0, 60.0)
    };
    let width = LABEL_W + total * zoom;
    let height = ROW * (rows.len().max(1) as f32 + 1.0) + 6.0;
    let selected: BTreeSet<Slot> = state.selected_slots().into_iter().collect();
    let mut hovered: Option<String> = None;

    egui::ScrollArea::horizontal()
        .id_salt("cin_timeline_scroll")
        .show(ui, |ui| {
            let (rect, response) =
                ui.allocate_exact_size(egui::vec2(width, height), egui::Sense::click_and_drag());
            let geo = Geometry {
                left: rect.left() + LABEL_W,
                zoom,
            };
            let first_row_top = rect.top() + ROW;
            let painter = ui.painter_at(rect);
            let visuals = ui.visuals().clone();
            let text_color = visuals.text_color();

            // Ruler.
            let tick = tick_step(zoom);
            let mut x = 0.0f32;
            while x <= total {
                let at = geo.left + x * zoom;
                let strong = ((x / tick).round() as i64) % 5 == 0;
                painter.line_segment(
                    [egui::pos2(at, first_row_top), egui::pos2(at, rect.bottom())],
                    egui::Stroke::new(1.0, visuals.weak_text_color().gamma_multiply(0.5)),
                );
                if strong {
                    painter.text(
                        egui::pos2(at + 2.0, rect.top()),
                        egui::Align2::LEFT_TOP,
                        format!("{x:.0}s"),
                        egui::FontId::proportional(10.0),
                        WEAK,
                    );
                }
                x += tick;
            }
            for key in &steps {
                if *key == 0 {
                    continue;
                }
                let at = geo.x_of(f64::from(*key));
                painter.line_segment(
                    [
                        egui::pos2(at, rect.top() + ROW * 0.2),
                        egui::pos2(at, first_row_top),
                    ],
                    egui::Stroke::new(1.0, visuals.weak_text_color().gamma_multiply(0.7)),
                );
            }
            painter.text(
                egui::pos2(rect.left() + 4.0, rect.top() + ROW * 0.1),
                egui::Align2::LEFT_TOP,
                format!(
                    "{} step{}",
                    steps.len(),
                    crate::ui::widgets::plural_suffix(steps.len())
                ),
                egui::FontId::proportional(10.0),
                WEAK,
            );

            // Rows and blocks.
            let pointer = response.hover_pos();
            let mut blocks: Vec<BlockView> = Vec::new();
            for (row, kind) in rows.iter().enumerate() {
                let y = first_row_top + ROW * row as f32;
                if row % 2 == 0 {
                    painter.rect_filled(
                        egui::Rect::from_min_size(
                            egui::pos2(rect.left(), y),
                            egui::vec2(width, ROW),
                        ),
                        0.0,
                        visuals.faint_bg_color,
                    );
                }
                let colour = track_colour(*kind);
                let track = timeline.tracks.iter().find(|track| track.kind == *kind);
                let label = match kind {
                    TrackKind::Actor(npc) => state.player.speaker_name(*npc),
                    other => other.label(),
                };
                if let (TrackKind::Actor(npc), Some(p)) = (kind, pointer) {
                    let label_rect = egui::Rect::from_min_size(
                        egui::pos2(rect.left(), y),
                        egui::vec2(LABEL_W, ROW),
                    );
                    if label_rect.contains(p) {
                        hovered = Some(format!("{label}: npc id {npc}"));
                    }
                }
                painter.text(
                    egui::pos2(rect.left() + 4.0, y + 5.0),
                    egui::Align2::LEFT_TOP,
                    shorten(&label, 19),
                    egui::FontId::proportional(11.0),
                    colour,
                );
                let Some(track) = track else {
                    painter.text(
                        egui::pos2(rect.left() + LABEL_W + 6.0, y + 6.0),
                        egui::Align2::LEFT_TOP,
                        "drop a block here",
                        egui::FontId::proportional(10.0),
                        WEAK.gamma_multiply(0.7),
                    );
                    continue;
                };
                painter.text(
                    egui::pos2(rect.left() + LABEL_W - 20.0, y + 6.0),
                    egui::Align2::RIGHT_TOP,
                    track.items.len().to_string(),
                    egui::FontId::proportional(10.0),
                    WEAK,
                );
                let mut stack = 0usize;
                let mut last_time: Option<u32> = None;
                for (index, item) in track.items.iter().enumerate() {
                    stack = if last_time == Some(item.time) {
                        stack + 1
                    } else {
                        0
                    };
                    last_time = Some(item.time);
                    let len = state.block_length(item);
                    let brect = block_rect(geo, y, item.time, len, stack);
                    let resizable =
                        palette::kind(&item.name).is_some_and(|kind| kind.length.is_some());
                    blocks.push(BlockView {
                        row,
                        index,
                        slot: Slot {
                            step: item.step,
                            item: item.action,
                        },
                        time: item.time,
                        rect: brect,
                        resizable,
                        name: item.name.clone(),
                        label: named_label(&item.label, &mut |id| state.player.speaker_name(id)),
                        raw: item.label.clone(),
                    });
                }
            }

            // The gesture's ghost.
            let moving: BTreeSet<Slot> = match &state.author.gesture {
                Some(Gesture::Move { slots, .. }) => slots.iter().copied().collect(),
                _ => BTreeSet::new(),
            };
            for block in &blocks {
                let colour = rows.get(block.row).map_or(WEAK, |kind| track_colour(*kind));
                let is_selected = selected.contains(&block.slot);
                let faded = moving.contains(&block.slot);
                let fill = if faded {
                    colour.gamma_multiply(0.35)
                } else {
                    colour
                };
                let mut brect = block.rect;
                if let Some(Gesture::Resize { slot, to_len, .. }) = &state.author.gesture {
                    if *slot == block.slot {
                        brect.set_width((*to_len as f32 * geo.px_per_gd()).max(14.0));
                    }
                }
                painter.rect_filled(brect, 2.0, fill);
                if block.resizable {
                    let edge = egui::Rect::from_min_max(
                        egui::pos2(brect.right() - EDGE, brect.top()),
                        brect.right_bottom(),
                    );
                    painter.rect_filled(edge, 2.0, crate::ui::style::EMBER_FORGE.scrim_edge);
                }
                if brect.width() > 40.0 {
                    painter.with_clip_rect(brect).text(
                        brect.left_center() + egui::vec2(3.0, 0.0),
                        egui::Align2::LEFT_CENTER,
                        shorten(&block.label, 40),
                        egui::FontId::proportional(10.0),
                        crate::ui::style::EMBER_FORGE.scrim_text,
                    );
                }
                if is_selected {
                    painter.rect_stroke(
                        brect.expand(2.0),
                        3.0,
                        egui::Stroke::new(2.0, visuals.strong_text_color()),
                        egui::StrokeKind::Outside,
                    );
                    if brect.width() <= 40.0 {
                        painter.text(
                            egui::pos2(brect.right() + 6.0, brect.top() + 2.0),
                            egui::Align2::LEFT_TOP,
                            shorten(&block.label, 44),
                            egui::FontId::proportional(11.0),
                            text_color,
                        );
                    }
                }
                if pointer.is_some_and(|p| brect.expand(3.0).contains(p)) {
                    hovered = Some(format!(
                        "{} at {}: {} [{}]",
                        block.name,
                        tl::time_text(block.time),
                        block.label,
                        block.raw
                    ));
                    let cursor = if block.resizable
                        && pointer.is_some_and(|p| grab_of(brect, true, p) == Some(Grab::RightEdge))
                    {
                        egui::CursorIcon::ResizeHorizontal
                    } else {
                        egui::CursorIcon::PointingHand
                    };
                    ui.ctx().set_cursor_icon(cursor);
                }
            }

            // The selection box being drawn (EDAUD-16).
            if let Some(Gesture::Box { from }) = &state.author.gesture {
                if let Some(pos) = pointer {
                    let box_rect = egui::Rect::from_two_pos(*from, pos).intersect(rect);
                    painter.rect_filled(
                        box_rect,
                        0.0,
                        visuals.strong_text_color().gamma_multiply(0.08),
                    );
                    painter.rect_stroke(
                        box_rect,
                        0.0,
                        egui::Stroke::new(1.0, visuals.strong_text_color()),
                        egui::StrokeKind::Inside,
                    );
                }
            }

            // The gesture's landing marker.
            if let Some(Gesture::Move {
                to_time,
                to_row,
                primary,
                ..
            }) = &state.author.gesture
            {
                let x = geo.x_of(f64::from(*to_time));
                painter.line_segment(
                    [egui::pos2(x, first_row_top), egui::pos2(x, rect.bottom())],
                    egui::Stroke::new(1.5, SELECTED),
                );
                if let Some(row) = to_row {
                    painter.rect_stroke(
                        egui::Rect::from_min_size(
                            egui::pos2(rect.left(), first_row_top + ROW * *row as f32),
                            egui::vec2(width, ROW),
                        ),
                        0.0,
                        egui::Stroke::new(1.0, SELECTED),
                        egui::StrokeKind::Inside,
                    );
                }
                let _ = primary;
                painter.text(
                    egui::pos2(x + 3.0, rect.top() + ROW * 0.2),
                    egui::Align2::LEFT_TOP,
                    tl::time_text(*to_time),
                    egui::FontId::proportional(10.0),
                    SELECTED,
                );
            }

            // The playhead.
            let playhead = geo.left + (state.player.time() as f32) * zoom;
            painter.line_segment(
                [
                    egui::pos2(playhead, rect.top() + ROW * 0.2),
                    egui::pos2(playhead, rect.bottom()),
                ],
                egui::Stroke::new(1.5, SELECTED),
            );
            painter.text(
                egui::pos2(playhead + 3.0, rect.top() + ROW * 0.2),
                egui::Align2::LEFT_TOP,
                format!("{:.1}s", state.player.time()),
                egui::FontId::proportional(10.0),
                SELECTED,
            );

            interact(ui, state, &response, rect, geo, &rows, &blocks);
        });
    if let Some(text) = hovered {
        ui.label(RichText::new(text).small().color(WEAK));
    } else {
        ui.label(
            RichText::new(
                "Click a block to select it (Shift adds, Ctrl toggles; a drag in the empty \
                 timeline draws a box around the blocks it touches); drag to move it \
                 in time or to another actor's row; drag the right edge of an effect to lengthen it; \
                 Delete removes the selection; drag in the ruler band to scrub.",
            )
            .small()
            .color(WEAK),
        );
    }
}

fn toolbar(ui: &mut egui::Ui, state: &mut CinematicState, seconds: f64) {
    ui.horizontal_wrapped(|ui| {
        // Undo and redo are the project History's (UX-06): the title bar and the dock own them,
        // and an undo here may take back another editor's step. The timeline keeps only the
        // editing verbs.
        let count = state.selected_slots().len();
        let delete = ui.add_enabled(count > 0, egui::Button::new(format!("Delete ({count})")));
        let delete = if count == 0 {
            delete.on_disabled_hover_text("Select one or more blocks first")
        } else {
            delete.on_hover_text("Delete the selected blocks (Delete key)")
        };
        if delete.clicked() {
            if let Err(error) = state.delete_selected() {
                state.note_error(error);
            }
        }
        // A wait is the shipped scripts' own hold: a step with no action (CUTSCENE-01-01). This
        // button puts one at the playhead; the palette's Wait card drops one at any time.
        let wait = ui.button("Wait here").on_hover_text(
            "Add an empty step at the playhead: the scene holds still until the next block \
             (a step's key is its wait, so no action is written)",
        );
        if wait.clicked() {
            let time = (state.player.time() * 10.0).round().max(0.0) as u32;
            if let Err(error) = state.add_wait(time) {
                state.note_error(error);
            }
        }
        ui.separator();
        widgets::checkbox(ui, true, &mut state.author.snap, "Snap")
            .on_hover_text("Snap dragged blocks to other blocks, the playhead and whole seconds (hold Alt to drag freely)");
        ui.separator();
        ui.label("Length (s)");
        let focused_before = ui.memory(|m| m.focused()).is_some();
        let response = ui.add(crate::ui::widgets::line_edit(&mut state.author.length_form).desired_width(46.0));
        if !response.has_focus() && !focused_before {
            state.author.length_form = number_text((seconds * 10.0).round() / 10.0);
        }
        if response.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter)) {
            match state.author.length_form.trim().parse::<f64>() {
                Ok(value) => {
                    if let Err(error) = state.set_scene_length(value) {
                        state.note_error(error);
                    }
                }
                Err(_) => state.note_error("the length must be a number of seconds".to_string()),
            }
        }
        response.on_hover_text("How long the scene lasts (its last step). Press Enter to change it.");
        ui.separator();
        ui.label("Zoom");
        let mut zoom = state.zoom;
        ui.add(egui::Slider::new(&mut zoom, 0.0..=80.0).text("px/s"));
        if ui.button("Fit").clicked() {
            zoom = 0.0;
        }
        state.zoom = zoom;
        ui.separator();
        ui.menu_button("Add row", |ui| {
            for (label, kind) in [
                ("Camera", TrackKind::Camera),
                ("Text & speech", TrackKind::Text),
                ("Effects", TrackKind::Effect),
                ("Sound", TrackKind::Sound),
                ("Script events", TrackKind::Event),
                ("Avatar", TrackKind::Actor(0)),
            ] {
                if ui.button(label).clicked() {
                    state.add_row(kind);
                    ui.close();
                }
            }
            ui.separator();
            ui.horizontal(|ui| {
                ui.label("Actor (npc id)");
                ui.add(crate::ui::widgets::line_edit(&mut state.author.row_actor).desired_width(54.0));
                if ui.button("Add").clicked() {
                    if let Ok(npc) = state.author.row_actor.trim().parse::<u32>() {
                        state.add_row(TrackKind::Actor(npc));
                        state.author.row_actor.clear();
                        ui.close();
                    }
                }
            });
        });
    });
}

/// Escape drops a drag and a picked block; ignored while a text field has the keyboard.
fn escape_gesture(ctx: &egui::Context, state: &mut CinematicState) {
    if !crate::ui::shortcuts::typing(ctx) && ctx.input(|i| i.key_pressed(egui::Key::Escape)) {
        state.author.gesture = None;
        state.author.armed = None;
    }
}

/// Everything the pointer does on the timeline: select, drag, resize, drop, scrub, delete.
fn interact(
    ui: &mut egui::Ui,
    state: &mut CinematicState,
    response: &egui::Response,
    rect: egui::Rect,
    geo: Geometry,
    rows: &[TrackKind],
    blocks: &[BlockView],
) {
    let ctx = ui.ctx().clone();
    let first_row_top = rect.top() + ROW;
    let alt = ui.input(|i| i.modifiers.alt);
    let snap = state.author.snap && !alt;
    let candidates_for = |state: &CinematicState, ignoring: &[Slot]| -> Vec<u32> {
        let mut out = state
            .cutscenes
            .get(state.scene)
            .map(|scene| tl::snap_candidates(scene, ignoring))
            .unwrap_or_default();
        out.push((state.player.time() * 10.0).round().max(0.0) as u32);
        out
    };

    // Escape drops a drag and a picked block, unless a text field has the keyboard (EDAUD-28).
    escape_gesture(&ctx, state);

    // A block dragged out of the palette is dropped here.
    let released = ui.input(|i| i.pointer.any_released());
    let pointer_now = ui.input(|i| i.pointer.interact_pos());
    if egui::DragAndDrop::has_payload_of_type::<Armed>(&ctx) {
        if let Some(pos) = pointer_now.filter(|pos| rect.contains(*pos)) {
            // Highlight the row it would land on.
            if let Some(row) = row_at(pos.y, first_row_top, rows.len()) {
                ui.painter().rect_stroke(
                    egui::Rect::from_min_size(
                        egui::pos2(rect.left(), first_row_top + ROW * row as f32),
                        egui::vec2(rect.width(), ROW),
                    ),
                    0.0,
                    egui::Stroke::new(1.5, SELECTED),
                    egui::StrokeKind::Inside,
                );
            }
        }
        if released {
            if let Some(armed) = egui::DragAndDrop::take_payload::<Armed>(&ctx) {
                if let Some(pos) = pointer_now.filter(|pos| rect.contains(*pos) && pos.x > geo.left)
                {
                    place(state, *armed, pos, geo, first_row_top, rows, snap);
                }
            }
        }
    }

    let origin = ui.input(|i| i.pointer.press_origin());
    let pointer = response.interact_pointer_pos();

    // A drag starts on a block (move or resize), or in the ruler band (scrub).
    if response.drag_started() {
        if let Some(origin) = origin {
            if origin.x > geo.left && origin.y >= first_row_top {
                let hit = blocks.iter().rev().find_map(|block| {
                    grab_of(block.rect, block.resizable, origin).map(|grab| (block, grab))
                });
                if let Some((block, grab)) = hit {
                    if !state.author.multi.contains(&block.slot)
                        && state.selected_slots() != [block.slot]
                    {
                        state.select_slots(&[block.slot]);
                    }
                    state.author.panel = Panel::Settings;
                    match grab {
                        Grab::RightEdge => {
                            let start = block.time;
                            let len = state.block_length(&TimelineItem {
                                step: block.slot.step,
                                action: block.slot.item,
                                time: block.time,
                                name: block.name.clone(),
                                label: String::new(),
                                program: None,
                            });
                            if let Some(kind) = palette::kind(&block.name) {
                                state.author.gesture = Some(Gesture::Resize {
                                    slot: block.slot,
                                    kind: kind.name,
                                    start,
                                    to_len: len.unwrap_or(10),
                                });
                            }
                        }
                        Grab::Body => {
                            let mut slots = state.selected_slots();
                            if !slots.contains(&block.slot) {
                                slots = vec![block.slot];
                            }
                            state.author.gesture = Some(Gesture::Move {
                                slots,
                                primary: block.slot,
                                grab: geo.gd_at(origin.x) - f64::from(block.time),
                                from_time: block.time,
                                from_row: block.row,
                                to_time: block.time,
                                to_row: Some(block.row),
                            });
                        }
                    }
                } else if !egui::DragAndDrop::has_payload_of_type::<Armed>(&ctx) {
                    // A drag in the empty timeline draws its selection box (EDAUD-16); the
                    // palette's armed block keeps its drop, not a box.
                    state.author.gesture = Some(Gesture::Box { from: origin });
                }
            }
        }
    }
    if response.dragged() {
        if let Some(pos) = pointer {
            match state.author.gesture.clone() {
                Some(Gesture::Move {
                    slots,
                    primary,
                    grab,
                    from_time,
                    from_row,
                    ..
                }) => {
                    let candidates = candidates_for(state, &slots);
                    let raw = geo.gd_at(pos.x) - grab;
                    let to_time = landing(raw, &candidates, geo, snap);
                    let to_row = row_at(pos.y, first_row_top, rows.len());
                    state.author.gesture = Some(Gesture::Move {
                        slots,
                        primary,
                        grab,
                        from_time,
                        from_row,
                        to_time,
                        to_row,
                    });
                    ctx.set_cursor_icon(egui::CursorIcon::Grabbing);
                }
                Some(Gesture::Resize {
                    slot, kind, start, ..
                }) => {
                    let candidates = candidates_for(state, &[slot]);
                    let end = landing(geo.gd_at(pos.x), &candidates, geo, snap);
                    state.author.gesture = Some(Gesture::Resize {
                        slot,
                        kind,
                        start,
                        to_len: end.saturating_sub(start).max(1),
                    });
                    ctx.set_cursor_icon(egui::CursorIcon::ResizeHorizontal);
                }
                Some(Gesture::Box { .. }) => {
                    ctx.set_cursor_icon(egui::CursorIcon::Crosshair);
                }
                None => {
                    // The ruler band scrubs the playhead.
                    if pos.y < first_row_top && pos.x > geo.left {
                        state.player.set_time(geo.gd_at(pos.x) / 10.0);
                        state.form_for = None;
                    }
                }
            }
        }
    }
    if response.drag_stopped() {
        if let Some(gesture) = state.author.gesture.take() {
            let result = match gesture {
                Gesture::Move {
                    slots,
                    primary,
                    from_time,
                    from_row,
                    to_time,
                    to_row,
                    ..
                } => {
                    let delta = i64::from(to_time) - i64::from(from_time);
                    let target = to_row
                        .filter(|row| *row != from_row)
                        .and_then(|row| rows.get(row).copied());
                    let _ = primary;
                    if delta == 0 && target.is_none() {
                        Ok(())
                    } else {
                        state.move_blocks(&slots, delta, target).map(|_| ())
                    }
                }
                Gesture::Resize { slot, to_len, .. } => state.resize_block(slot, to_len),
                Gesture::Box { from } => {
                    // The box selects what it touches (EDAUD-16); a drag that never grew into a
                    // box is the click's business (the click clears or keeps as it did).
                    if let Some(pos) = pointer {
                        let box_rect = egui::Rect::from_two_pos(from, pos);
                        if box_rect.area() > 4.0 {
                            let slots: Vec<Slot> = blocks
                                .iter()
                                .filter(|block| block.rect.intersects(box_rect))
                                .map(|block| block.slot)
                                .collect();
                            state.select_slots(&slots);
                        }
                    }
                    Ok(())
                }
            };
            if let Err(error) = result {
                state.note_error(error);
            }
        }
    }

    // A click selects (or places the picked block).
    if response.clicked() {
        if let Some(pos) = pointer {
            if pos.x > geo.left && pos.y >= first_row_top {
                let hit = blocks
                    .iter()
                    .rev()
                    .find(|block| block.rect.expand(3.0).contains(pos));
                if let Some(Armed::Kind(_) | Armed::Preset(_) | Armed::Wait) = state.author.armed {
                    if hit.is_none() {
                        if let Some(armed) = state.author.armed {
                            place(state, armed, pos, geo, first_row_top, rows, snap);
                        }
                    }
                } else if let Some(block) = hit {
                    // One multi-select rule (EDAUD-16): on a canvas Shift adds and Ctrl toggles
                    // (in lists Ctrl toggles and Shift takes a range).
                    let (add, toggle) =
                        ui.input(|i| (i.modifiers.shift, i.modifiers.command || i.modifiers.ctrl));
                    if toggle || add {
                        let mut slots = state.selected_slots();
                        let held = slots.iter().position(|slot| *slot == block.slot);
                        if toggle {
                            if let Some(at) = held {
                                slots.remove(at);
                            } else {
                                slots.insert(0, block.slot);
                            }
                        } else if held.is_none() {
                            slots.insert(0, block.slot);
                        }
                        state.select_slots(&slots);
                    } else {
                        state.select_slots(&[block.slot]);
                    }
                    state.author.panel = Panel::Settings;
                    let _ = block.index;
                } else {
                    state.select_slots(&[]);
                }
            } else if pos.y < first_row_top && pos.x > geo.left {
                state.player.set_time(geo.gd_at(pos.x) / 10.0);
                state.form_for = None;
            }
        }
    }

    // Delete removes the selection, unless a text field is being typed in.
    let over = ui
        .input(|i| i.pointer.hover_pos())
        .is_some_and(|pos| rect.contains(pos));
    if over
        && !crate::ui::shortcuts::typing(&ctx)
        && ui.input(|i| i.key_pressed(egui::Key::Delete))
        && !state.selected_slots().is_empty()
    {
        if let Err(error) = state.delete_selected() {
            state.note_error(error);
        }
    }
}

/// Place a picked or dropped block or preset at the pointer.
fn place(
    state: &mut CinematicState,
    armed: Armed,
    pos: egui::Pos2,
    geo: Geometry,
    first_row_top: f32,
    rows: &[TrackKind],
    snap: bool,
) {
    let candidates = state
        .cutscenes
        .get(state.scene)
        .map(|scene| tl::snap_candidates(scene, &[]))
        .unwrap_or_default();
    let time = landing(geo.gd_at(pos.x), &candidates, geo, snap);
    let row = row_at(pos.y, first_row_top, rows.len()).and_then(|row| rows.get(row).copied());
    let result = match armed {
        Armed::Kind(name) => {
            let Some(kind) = palette::kind(name) else {
                return;
            };
            let track = match row {
                Some(track) if palette::fits(kind, track) => track,
                _ => palette::row_of(kind, state.first_actor_row()),
            };
            state.add_block(name, track, time)
        }
        Armed::Preset(index) => {
            let a = match row {
                Some(TrackKind::Actor(npc)) => npc,
                _ => state
                    .author
                    .preset_actors
                    .first()
                    .and_then(|text| text.trim().parse::<u32>().ok())
                    .unwrap_or(0),
            };
            let b = state
                .author
                .preset_actors
                .get(1)
                .and_then(|text| text.trim().parse::<u32>().ok())
                .unwrap_or(if a == 1 { 2 } else { 1 });
            let cell = state
                .player
                .stage()
                .cell_at(a, f64::from(time) / 10.0)
                .unwrap_or((0, 0));
            state.add_preset(index, time, [a, b], cell)
        }
        Armed::Wait => state.add_wait(time),
    };
    if let Err(error) = result {
        state.note_error(error);
    }
}

impl CinematicState {
    /// The first actor row of the timeline (a block that needs an actor lands there).
    fn first_actor_row(&self) -> Option<u32> {
        self.rows().into_iter().find_map(|kind| match kind {
            TrackKind::Actor(npc) => Some(npc),
            _ => None,
        })
    }

    /// Used by the tests and the scripted steps: the open file's path in the mod, when written.
    pub fn mod_script_path(&self) -> Option<std::path::PathBuf> {
        let (platform, name) = self.open.as_ref()?;
        let mod_dir = self.mod_path()?;
        let path = mod_dir
            .join("script")
            .join(format!("p{platform}"))
            .join(name);
        path.is_file().then_some(path)
    }
}

#[allow(dead_code)]
fn unused(_: &Path) {}

#[cfg(test)]
mod tests {
    #![allow(
        clippy::unwrap_used,
        clippy::expect_used,
        clippy::panic,
        clippy::indexing_slicing
    )]

    use super::*;
    use std::path::PathBuf;

    /// EDAUD-28: the timeline's Escape stays with a focused text field; without one it drops the
    /// picked block and the drag.
    #[test]
    fn the_timeline_escape_waits_for_a_focused_field() {
        let mut state = CinematicState::new();
        state.author.armed = Some(Armed::Wait);
        state.author.gesture = Some(Gesture::Resize {
            slot: Slot { step: 0, item: 0 },
            kind: "Wait",
            start: 0,
            to_len: 10,
        });
        let ctx = egui::Context::default();
        let id = egui::Id::unique("timeline-escape-field");
        let mut text = String::new();
        let screen = Some(egui::Rect::from_min_size(
            egui::Pos2::ZERO,
            egui::vec2(1200.0, 800.0),
        ));
        let mut first = ctx.run_pass(
            egui::RawInput {
                screen_rect: screen,
                ..egui::RawInput::default()
            },
            |ctx| {
                ctx.root_ui(|ui| {
                    ui.add(egui::TextEdit::singleline(&mut text).id(id));
                    ui.memory_mut(|memory| memory.request_focus(id));
                });
            },
        );
        first.textures_delta.clear();
        crate::ui::shortcuts::record_focus(&ctx);
        let escape = || egui::RawInput {
            screen_rect: screen,
            events: vec![egui::Event::Key {
                key: egui::Key::Escape,
                physical_key: Some(egui::Key::Escape),
                pressed: true,
                repeat: false,
                modifiers: egui::Modifiers::NONE,
            }],
            ..egui::RawInput::default()
        };
        let mut output = ctx.run_pass(escape(), |ctx| {
            ctx.root_ui(|ui| {
                ui.add(egui::TextEdit::singleline(&mut text).id(id));
                escape_gesture(ui.ctx(), &mut state);
            });
        });
        output.textures_delta.clear();
        assert!(
            state.author.armed.is_some(),
            "Esc in a field keeps the pick"
        );
        assert!(
            state.author.gesture.is_some(),
            "Esc in a field keeps the drag"
        );

        let ctx = egui::Context::default();
        let mut output = ctx.run_pass(escape(), |ctx| {
            ctx.root_ui(|ui| escape_gesture(ui.ctx(), &mut state));
        });
        output.textures_delta.clear();
        assert!(state.author.armed.is_none());
        assert!(state.author.gesture.is_none());
    }

    const SCRIPT: &str = "CreateCutScene\n{\n\tName = \"T\", CameraScript = \"\", PlayOnlyOnce = TRUE,\n\tBeginConditions = {},\n\tBeginActions = {},\n\tTimedActions =\n\t{\n\t\t[0] = {},\n\t\t[20] =\n\t\t{\n\t\t\tGoto {X = 1, Y = 2, NpcId = 5},\n\t\t},\n\t\t[50] =\n\t\t{\n\t\t\tSetEffect {Effect = \"Campfire\", NpcId = 5, Length = 2000, TargetType = Figure},\n\t\t},\n\t},\n}\n";

    /// A fake install with one cutscene script on platform 1, and an empty mod folder.
    fn fixture(tag: &str) -> (CinematicState, PathBuf) {
        let dir =
            std::env::temp_dir().join(format!("openforce-author-{}-{tag}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let install = dir.join("install");
        let scripts = install.join("script").join("p1");
        std::fs::create_dir_all(&scripts).unwrap();
        std::fs::write(scripts.join("n0_CutsceneT.lua"), SCRIPT).unwrap();
        std::fs::write(
            scripts.join("n0.lua"),
            "function CreateStateMachine(_Type,_PlatformId,_NpcId,_X,_Y)\nBeginDefinition(_Type,_PlatformId,_NpcId,_X,_Y)\nEndDefinition()\nend\n",
        )
        .unwrap();
        let mod_dir = dir.join("mod");
        std::fs::create_dir_all(&mod_dir).unwrap();
        let mut state = CinematicState::new();
        state.lua_root = install.clone();
        state.install = install.display().to_string();
        state.files = parse::discover(&install);
        state.set_mod_dir(Some(&mod_dir));
        state.open_script(1, "n0_CutsceneT.lua").unwrap();
        (state, dir)
    }

    fn names(state: &CinematicState) -> Vec<(u32, String)> {
        state
            .cutscenes
            .get(state.scene)
            .unwrap()
            .steps
            .iter()
            .flat_map(|step| step.items.iter().map(|item| (step.key, item.name.clone())))
            .collect()
    }

    /// A wait is an empty step: the shipped scripts' own way to hold a scene still. It is written
    /// as `[<time>] = {}` (no invented action), reads back as a step with no items, changes no
    /// other step's time and is one undo step.
    #[test]
    fn a_wait_is_an_empty_step_and_is_undone() {
        let (mut state, _) = fixture("wait");
        let keys = |state: &CinematicState| -> Vec<u32> {
            state.cutscenes[state.scene]
                .steps
                .iter()
                .map(|step| step.key)
                .collect()
        };
        assert_eq!(keys(&state), vec![0, 20, 50]);
        state.add_wait(35).unwrap();
        assert_eq!(keys(&state), vec![0, 20, 35, 50]);
        let step = state.cutscenes[state.scene]
            .steps
            .iter()
            .find(|step| step.key == 35)
            .unwrap();
        assert!(step.items.is_empty(), "a wait adds no action");
        // A time that already holds a step is refused, and refuses nothing else.
        let error = state.add_wait(20).unwrap_err();
        assert!(error.contains("already has a step"), "{error}");
        assert_eq!(keys(&state), vec![0, 20, 35, 50]);
        // One undo step takes the wait back.
        state.undo().unwrap();
        assert_eq!(keys(&state), vec![0, 20, 50]);
        // The scripted form of the same edit.
        state.apply_step("wait=4.5").unwrap();
        assert_eq!(keys(&state), vec![0, 20, 45, 50]);
    }

    /// The scripted speech step is `FILE[,TAG[,overwrite]]`: the tag names the file, a second
    /// import under a used tag is refused, and only the `overwrite` word replaces the take.
    #[test]
    fn the_speech_step_reads_file_tag_and_overwrite() {
        let Some(corpus) = std::env::var_os("SPELLFORCE_CORPUS").filter(|v| !v.is_empty()) else {
            return;
        };
        let speech_dir = std::path::PathBuf::from(corpus)
            .join("sound")
            .join("speech");
        let Some(source) = std::fs::read_dir(&speech_dir).ok().and_then(|entries| {
            entries
                .flatten()
                .map(|entry| entry.path())
                .find(|path| path.extension().is_some_and(|ext| ext == "mp3"))
        }) else {
            return;
        };
        let file = source.display().to_string();
        let (mut state, _) = fixture("speechstep");
        state
            .apply_step(&format!("speech={file},MyTake"))
            .expect("the file imports under the tag");
        let target = state
            .mod_path()
            .expect("the fixture has a mod")
            .join("sound/speech/mytake.mp3");
        assert!(target.is_file(), "{}", target.display());
        let first = std::fs::read(&target).unwrap();
        // The same tag again is refused by default: the take is not replaced silently.
        let error = state
            .apply_step(&format!("speech={file},MyTake"))
            .expect_err("a used tag is refused");
        assert!(error.contains("already in this mod"), "{error}");
        assert_eq!(std::fs::read(&target).unwrap(), first);
        // `overwrite` replaces it; a third word that is not a word for it is refused.
        state
            .apply_step(&format!("speech={file},MyTake,overwrite"))
            .expect("overwrite replaces the take");
        assert!(target.is_file());
        assert!(state
            .apply_step(&format!("speech={file},MyTake,maybe"))
            .is_err());
        // No tag: the recording's own file name becomes the tag.
        let stem = source.file_stem().unwrap().to_string_lossy().to_lowercase();
        let other = state
            .mod_path()
            .expect("the fixture has a mod")
            .join(format!("sound/speech/{stem}.mp3"));
        state
            .apply_step(&format!("speech={file}"))
            .expect("the file's own name is the tag");
        assert!(other.is_file(), "{}", other.display());
        // An invalid tag is refused before anything is written.
        assert!(state.apply_step(&format!("speech={file},con")).is_err());
    }

    #[test]
    fn a_dropped_block_is_written_selected_and_undone() {
        let (mut state, dir) = fixture("add");
        state
            .add_block("LookAtDirection", TrackKind::Actor(5), 30)
            .unwrap();
        assert!(names(&state).contains(&(30, "LookAtDirection".to_string())));
        let selected = state.selected_slots();
        assert_eq!(selected.len(), 1);
        let item = state.slot_item(selected[0]).unwrap();
        assert_eq!(item.number("NpcId"), Some(5.0), "the row's actor");
        assert!(state.mod_script_path().is_some(), "written into the mod");
        assert!(state.can_undo() && !state.can_redo());
        state.undo().unwrap();
        assert!(!names(&state).contains(&(30, "LookAtDirection".to_string())));
        assert!(state.can_redo());
        state.redo().unwrap();
        assert!(names(&state).contains(&(30, "LookAtDirection".to_string())));
        // The install's own file never changes.
        let original =
            std::fs::read_to_string(dir.join("install/script/p1/n0_CutsceneT.lua")).unwrap();
        assert_eq!(original, SCRIPT);
    }

    /// Every committed timeline edit is one named step in the project History (UX-06). Undo and
    /// redo are driven *by* that list, so they note nothing; creating a scene clears its stacks and
    /// is no step either (the shell forgets the Cutscenes steps through `creation_serial`).
    #[test]
    fn an_authoring_edit_notes_one_history_step_and_undo_notes_none() {
        let (mut state, _) = fixture("history");
        assert!(state.take_steps().is_empty(), "a fresh panel notes nothing");
        state
            .add_block("LookAtDirection", TrackKind::Actor(5), 30)
            .unwrap();
        let steps = state.take_steps();
        assert_eq!(steps.len(), 1, "one edit, one step");
        assert_eq!(steps[0].owner(), Owner::Cutscene);
        assert_eq!(steps[0].name(), "add turn to a direction");
        state.undo().unwrap();
        assert!(
            state.take_steps().is_empty(),
            "an undo is the history's own step, not a new edit"
        );
        state.redo().unwrap();
        assert!(state.take_steps().is_empty(), "a redo notes nothing");
        // A refused edit notes nothing.
        assert!(state
            .add_block("CutSceneSay", TrackKind::Camera, 10)
            .is_err());
        assert!(state.take_steps().is_empty());
        // A creation clears the authoring stacks, so it must not leave a step behind.
        state.new_cutscene(1, "Hook").unwrap();
        assert!(state.take_steps().is_empty());
        assert_eq!(state.creation_serial(), 1);
    }

    #[test]
    fn a_block_goes_only_on_a_row_it_fits() {
        let (mut state, _) = fixture("fit");
        let error = state
            .add_block("CutSceneSay", TrackKind::Camera, 10)
            .unwrap_err();
        assert!(error.contains("does not go on"), "{error}");
        let error = state
            .add_block("ExecuteCameraScript", TrackKind::Camera, 10)
            .unwrap_err();
        assert!(error.contains("camera program"), "{error}");
        assert!(!state.can_undo(), "a refused edit leaves no history");
    }

    #[test]
    fn moving_blocks_shifts_their_time_and_follows_the_actor_row() {
        let (mut state, _) = fixture("move");
        let goto = Slot { step: 1, item: 0 };
        let moved = state
            .move_blocks(&[goto], 15, Some(TrackKind::Actor(9)))
            .unwrap();
        assert_eq!(moved.len(), 1);
        let item = state.slot_item(moved[0]).unwrap();
        assert_eq!(item.name, "Goto");
        assert_eq!(item.number("NpcId"), Some(9.0));
        assert_eq!(state.slot_time(moved[0]), Some(35));
        state.undo().unwrap();
        let item = state.slot_item(goto).unwrap();
        assert_eq!(item.number("NpcId"), Some(5.0));
        assert_eq!(state.slot_time(goto), Some(20));
    }

    #[test]
    fn resizing_an_effect_writes_its_length() {
        let (mut state, _) = fixture("resize");
        let effect = Slot { step: 2, item: 0 };
        state.resize_block(effect, 45).unwrap();
        let slot = state.selected_slots()[0];
        assert_eq!(
            state.slot_item(slot).unwrap().number("Length"),
            Some(4500.0)
        );
        let goto = Slot { step: 1, item: 0 };
        assert!(state
            .resize_block(goto, 20)
            .unwrap_err()
            .contains("no length"));
    }

    #[test]
    fn several_blocks_are_deleted_in_one_undo_step() {
        let (mut state, _) = fixture("delete");
        state.select_slots(&[Slot { step: 1, item: 0 }, Slot { step: 2, item: 0 }]);
        state.delete_selected().unwrap();
        assert!(!names(&state)
            .iter()
            .any(|(_, name)| name == "Goto" || name == "SetEffect"));
        state.undo().unwrap();
        assert!(names(&state).iter().any(|(_, name)| name == "Goto"));
        assert!(names(&state).iter().any(|(_, name)| name == "SetEffect"));
    }

    #[test]
    fn the_form_writes_every_parameter_and_refuses_bad_ones() {
        let (mut state, _) = fixture("form");
        let goto = Slot { step: 1, item: 0 };
        state.load_form(goto);
        assert!(state
            .author
            .form
            .iter()
            .any(|(name, value)| name == "X" && value == "1"));
        let mut values = state.author.form.clone();
        for (name, value) in &mut values {
            match name.as_str() {
                "X" => *value = "40".into(),
                "WalkMode" => *value = "Run".into(),
                _ => {}
            }
        }
        values.push(("Range".into(), "3".into()));
        values.push(("WalkMode".into(), "Run".into()));
        state.set_block_values(goto, &values).unwrap();
        let slot = state.selected_slots()[0];
        let item = state.slot_item(slot).unwrap();
        assert_eq!(item.number("X"), Some(40.0));
        assert_eq!(item.number("Range"), Some(3.0));
        assert_eq!(item.word("WalkMode"), Some("Run"));
        // A bad value is refused in words and changes nothing.
        let history = state.author.undo.len();
        let bad = vec![
            ("X".to_string(), "far".to_string()),
            ("Y".to_string(), "2".to_string()),
            ("NpcId".to_string(), "5".to_string()),
        ];
        let error = state.set_block_values(slot, &bad).unwrap_err();
        assert!(error.contains("not a number"), "{error}");
        assert_eq!(state.author.undo.len(), history);
        // An optional parameter left empty is removed.
        state.load_form(slot);
        let mut values = state.author.form.clone();
        for (name, value) in &mut values {
            if name == "Range" {
                value.clear();
            }
        }
        state.set_block_values(slot, &values).unwrap();
        let slot = state.selected_slots()[0];
        assert!(state.slot_item(slot).unwrap().number("Range").is_none());
    }

    #[test]
    fn a_whole_scene_is_authored_by_steps_and_read_back() {
        let (mut state, dir) = fixture("steps");
        state.apply_step("new=1,The big escape").unwrap();
        assert_eq!(
            state.open,
            Some((1, "n0_CutsceneTheBigEscape.lua".to_string()))
        );
        assert_eq!(state.cutscenes.len(), 1);
        for step in [
            "add=LookAtFigure,actor:3107,0",
            "set=Target,3108",
            "add=CutSceneSay,text,0.5",
            "set=String,Hello there, friend.",
            "set=NpcId,3107",
            "add=WaitForEndOfSpeech,event,1.5",
            "add=SetEffect,effect,2",
            "set=Effect,Campfire",
            "set=Length,4000",
            "add=Goto,actor:3108,2.5",
            "set=X,17",
            "set=Y,23",
            "add=PlaySound,sound,4",
            "length=6",
        ] {
            state
                .apply_step(step)
                .unwrap_or_else(|e| panic!("{step}: {e}"));
        }
        let bytes = std::fs::read(state.mod_script_path().unwrap()).unwrap();
        let docs = writer::SceneDoc::read_all(&bytes);
        assert_eq!(docs.len(), 1);
        assert_eq!(docs[0].name, "The big escape");
        let flat: Vec<(u32, String)> = docs[0]
            .steps
            .iter()
            .flat_map(|step| step.items.iter().map(|item| (step.key, item.render())))
            .collect();
        assert!(
            flat.contains(&(0, "LookAtFigure {NpcId = 3107, Target = 3108}".to_string())),
            "{flat:?}"
        );
        assert!(
            flat.iter().any(|(at, text)| *at == 5
                && text.starts_with("CutSceneSay {")
                && text.contains("\"Hello there, friend.\"")
                && text.contains("NpcId = 3107")),
            "{flat:?}"
        );
        assert!(
            flat.contains(&(15, "WaitForEndOfSpeech".to_string())),
            "{flat:?}"
        );
        assert!(
            flat.iter().any(|(at, text)| *at == 20
                && text.contains("Effect = \"Campfire\"")
                && text.contains("Length = 4000")),
            "{flat:?}"
        );
        assert!(
            flat.iter().any(|(at, text)| *at == 25
                && text.starts_with("Goto {")
                && text.contains("X = 17")
                && text.contains("Y = 23")
                && text.contains("NpcId = 3108")),
            "{flat:?}"
        );
        assert!(
            docs[0].steps.iter().any(|step| step.key == 60),
            "the scene lasts six seconds"
        );
        // The model sees the tracks the steps made.
        let kinds: Vec<TrackKind> = state
            .timeline()
            .unwrap()
            .tracks
            .iter()
            .map(|t| t.kind)
            .collect();
        assert!(
            kinds.contains(&TrackKind::Actor(3107))
                && kinds.contains(&TrackKind::Actor(3108))
                && kinds.contains(&TrackKind::Text)
        );
        // And the registry carries the dofile line.
        let n0 = std::fs::read_to_string(dir.join("mod/script/p1/n0.lua")).unwrap();
        assert!(n0.contains("n0_CutsceneTheBigEscape.lua"));
        // Every edit is one undo step.
        let mut undone = 0;
        while state.can_undo() {
            state.apply_step("undo").unwrap();
            undone += 1;
        }
        assert!(undone >= 10, "{undone}");
        // Only the scene's default camera is left.
        assert_eq!(names(&state), vec![(0, "ExecuteCameraScript".to_string())]);
    }

    #[test]
    fn a_new_scene_has_a_default_camera_that_writes_and_parses_back() {
        let (mut state, dir) = fixture("camera-new");
        state.new_cutscene(1, "Fly over").unwrap();
        let bytes = std::fs::read(state.mod_script_path().unwrap()).unwrap();
        let programs = parse::programs(&bytes);
        let program = programs.get("CameraFlyOver").expect("the camera program");
        assert_eq!(program.flights.len(), 1);
        let flight = &program.flights[0];
        assert_eq!((flight.since, flight.until), (0.0, 3.0));
        assert_eq!(flight.file, "script\\p1\\n0_CameraFlyOver.lua");
        // The program is defined before the scene, the block runs it at 0 s.
        let scene = &parse::cutscenes(&bytes)[0];
        let at = String::from_utf8_lossy(&bytes)
            .find("CameraFlyOver =")
            .unwrap();
        assert!(at < scene.span.start);
        assert_eq!(
            scene.steps[0].items[0].word("Script"),
            Some("CameraFlyOver")
        );
        // The spline file is in the mod, with the engine's minimum of four points, each looking at
        // the target.
        let (path, spline) =
            super::super::super::spline::read(&dir.join("mod"), &flight.file).unwrap();
        assert!(path.starts_with(dir.join("mod")));
        assert_eq!(spline.points.len(), 4);
        assert!(spline.valid());
        assert!(spline.points.iter().all(|point| matches!(
            point.look,
            Some(super::super::super::spline::Look::Position(_))
        )));
        // The model sees a camera row with the flight's length.
        let timeline = state.timeline().unwrap();
        let camera = timeline
            .tracks
            .iter()
            .find(|t| t.kind == TrackKind::Camera)
            .unwrap();
        assert_eq!(state.block_length(&camera.items[0]), Some(30));
        // A second camera takes a fresh name; its points edit through the spline writer.
        state.apply_step("camera=new,4").unwrap();
        assert!(state.programs.contains_key("CameraFlyOver2"));
        let moved = super::super::super::spline::write(
            &state.lua_root,
            &dir.join("mod"),
            &flight.file,
            &super::super::super::spline::Edit::MovePoint {
                index: 1,
                position: [1.0, 2.0, 3.0],
            },
        )
        .unwrap();
        assert_eq!(moved.points, 4);
    }

    #[test]
    fn the_start_trigger_is_written_through_a_step_and_read_back() {
        let (mut state, _) = fixture("trigger");
        state.apply_step("new=1,Ambush").unwrap();
        assert!(
            state.trigger_lines().is_empty(),
            "a new scene starts with the map"
        );
        state
            .apply_step("trigger=PlayerUnitInRange,X=171,Y=214,Range=8,UpdateInterval=5")
            .unwrap();
        let lines = state.trigger_lines();
        assert_eq!(lines.len(), 1);
        assert_eq!(
            lines[0],
            "PlayerUnitInRange {X = 171, Y = 214, Range = 8, UpdateInterval = 5}"
        );
        let bytes = std::fs::read(state.mod_script_path().unwrap()).unwrap();
        let scene = &parse::cutscenes(&bytes)[0];
        assert_eq!(scene.begin_conditions[0].number("Range"), Some(8.0));
        assert!(!scene.steps.is_empty(), "the timed actions are untouched");
        assert!(state.apply_step("trigger=Nonsense").is_err());
        assert!(state
            .apply_step("trigger=PlayerUnitInRange,X=far,Y=1,Range=2")
            .is_err());
        state.apply_step("undo").unwrap();
        assert!(state.trigger_lines().is_empty());
        state.apply_step("redo").unwrap();
        state.apply_step("trigger=none").unwrap();
        assert!(state.trigger_lines().is_empty());
    }

    #[test]
    fn a_start_trigger_edits_only_its_own_condition() {
        let (mut state, _) = fixture("trigger_own");
        state.apply_step("new=1,Ambush").unwrap();
        state
            .apply_step("trigger=PlayerUnitInRange,X=171,Y=214,Range=8,UpdateInterval=5")
            .unwrap();
        // A second kind joins the first; a third call of the first kind replaces it in place.
        state
            .apply_step("trigger=IsGlobalFlagTrue,Name=FLAG_A,UpdateInterval=5")
            .unwrap();
        let before = state.trigger_lines();
        assert_eq!(before.len(), 2, "{before:?}");
        state
            .apply_step("trigger=PlayerUnitInRange,X=1,Y=2,Range=3,UpdateInterval=5")
            .unwrap();
        let after = state.trigger_lines();
        assert_eq!(after.len(), 2, "the other condition stays");
        assert!(after[0].contains("X = 1"), "{after:?}");
        assert_eq!(after[1], before[1]);
        // Without a second condition the same call replaces the only one.
        state.apply_step("trigger=none").unwrap();
        state
            .apply_step("trigger=PlayerUnitInRange,X=5,Y=6,Range=7,UpdateInterval=5")
            .unwrap();
        state
            .apply_step("trigger=PlayerUnitInRange,X=9,Y=6,Range=7,UpdateInterval=5")
            .unwrap();
        assert_eq!(state.trigger_lines().len(), 1);
        assert!(state.trigger_lines()[0].contains("X = 9"));
    }

    #[test]
    fn undoing_a_new_camera_removes_its_spline_file() {
        let (mut state, dir) = fixture("camera_undo");
        state.apply_step("new=1,FlyOver").unwrap();
        let splines = |dir: &std::path::Path| {
            let mut found = Vec::new();
            let mut stack = vec![dir.join("mod")];
            while let Some(next) = stack.pop() {
                for entry in std::fs::read_dir(&next).into_iter().flatten().flatten() {
                    let path = entry.path();
                    if path.is_dir() {
                        stack.push(path);
                    } else if path
                        .file_name()
                        .is_some_and(|n| n.to_string_lossy().starts_with("n0_Camera"))
                    {
                        found.push(path);
                    }
                }
            }
            found
        };
        let base = splines(&dir).len();
        state.apply_step("camera=new,3").unwrap();
        assert_eq!(splines(&dir).len(), base + 1, "{:?}", splines(&dir));
        state.apply_step("undo").unwrap(); // the camera block
        state.apply_step("undo").unwrap(); // the program
        assert_eq!(splines(&dir).len(), base, "the spline file is gone");
        state.apply_step("redo").unwrap();
        state.apply_step("redo").unwrap();
        assert_eq!(splines(&dir).len(), base + 1, "a redo writes it back");
    }

    #[test]
    fn presets_land_as_blocks_on_the_actors_rows() {
        let (mut state, _) = fixture("preset");
        state.apply_step("preset=Two actors talk,1,10,11").unwrap();
        let rows = state.rows();
        assert!(rows.contains(&TrackKind::Actor(10)) && rows.contains(&TrackKind::Actor(11)));
        assert!(rows.contains(&TrackKind::Text));
        assert!(state.apply_step("preset=Nonsense,1").is_err());
        state.undo().unwrap();
        assert!(!state.rows().contains(&TrackKind::Actor(10)));
    }

    #[test]
    fn a_camera_block_needs_a_program_and_takes_a_copied_one() {
        let (mut state, _) = fixture("camera");
        let text = "\n  Camera:ScriptReset()\n  Camera:ScriptAddSpline(0,5,1,\"script\\\\p1\\\\n0_CamX.lua\")\n  Camera:ScriptStart()\n";
        let name = state.add_camera_program("CamX", text).unwrap();
        assert_eq!(name, "CamX");
        assert_eq!(state.add_camera_program("CamX", text).unwrap(), "CamX2");
        state
            .add_block("ExecuteCameraScript", TrackKind::Camera, 10)
            .unwrap();
        let slot = state.selected_slots()[0];
        assert_eq!(state.slot_item(slot).unwrap().word("Script"), Some("CamX"));
        // The camera block is as long as its flight.
        let timeline = state.timeline().unwrap();
        let camera = timeline
            .tracks
            .iter()
            .find(|t| t.kind == TrackKind::Camera)
            .unwrap();
        assert_eq!(state.block_length(&camera.items[0]), Some(50));
    }

    #[test]
    fn the_scene_length_changes_the_last_step() {
        let (mut state, _) = fixture("length");
        state.set_scene_length(9.0).unwrap();
        assert_eq!(state.scene().unwrap().last_step(), 90);
        assert!(state.set_scene_length(0.0).is_err());
        let error = state.set_scene_length(3.0).unwrap_err();
        assert!(error.contains("starts at"), "{error}");
        // The effect block stays where it was.
        assert!(names(&state)
            .iter()
            .any(|(at, name)| *at == 50 && name == "SetEffect"));
    }

    #[test]
    fn dragging_logic_snaps_and_hits() {
        let geo = Geometry {
            left: 100.0,
            zoom: 40.0,
        };
        assert_eq!(geo.px_per_gd(), 4.0);
        assert_eq!(geo.x_of(10.0), 140.0);
        assert!((geo.gd_at(140.0) - 10.0).abs() < 1e-9);
        // Near a block's time it snaps there, else to a whole second, else to the step.
        assert_eq!(landing(23.0, &[24], geo, true), 24);
        assert_eq!(landing(31.0, &[], geo, true), 30);
        assert_eq!(landing(36.0, &[], geo, true), 36);
        assert_eq!(landing(31.0, &[24], geo, false), 31);
        assert_eq!(landing(-5.0, &[], geo, false), 0);
        // Rows.
        assert_eq!(row_at(10.0, 24.0, 3), None);
        assert_eq!(row_at(30.0, 24.0, 3), Some(0));
        assert_eq!(row_at(24.0 + ROW * 2.5, 24.0, 3), Some(2));
        assert_eq!(row_at(24.0 + ROW * 3.5, 24.0, 3), None);
        // A block with a length is wide enough to grab; its edge resizes, its body moves.
        let rect = block_rect(geo, 24.0, 10, Some(20), 0);
        assert!(rect.width() >= 80.0);
        let edge = egui::pos2(rect.right() - 2.0, rect.center().y);
        let body = egui::pos2(rect.center().x, rect.center().y);
        assert_eq!(grab_of(rect, true, edge), Some(Grab::RightEdge));
        assert_eq!(grab_of(rect, true, body), Some(Grab::Body));
        assert_eq!(grab_of(rect, false, edge), Some(Grab::Body));
        assert_eq!(grab_of(rect, true, egui::pos2(0.0, 0.0)), None);
        // A marker is 9 px wide.
        assert_eq!(block_rect(geo, 24.0, 10, None, 0).width(), 9.0);
    }

    #[test]
    fn block_labels_name_the_npcs_and_the_form_finds_speech_like_the_player() {
        let mut lookup = |id: u32| {
            if id == 0 {
                "Avatar".to_string()
            } else {
                format!("Rohen{id}")
            }
        };
        assert_eq!(
            named_label("Campfire on npc 0", &mut lookup),
            "Campfire on Avatar"
        );
        assert_eq!(
            named_label("npc 3107: cutrohenGrf001", &mut lookup),
            "Rohen3107: cutrohenGrf001"
        );
        assert_eq!(
            named_label("no ids here, npc x", &mut lookup),
            "no ids here, npc x"
        );
        let names = BTreeMap::new();
        assert_eq!(name_only(&names, 0), "Avatar");
        // A speech file in the mod's sound folder is found by its tag in any case, through the
        // same lookup the player uses (mod -> loose -> paks).
        let (mut state, dir) = fixture("speech");
        let speech = dir.join("mod").join("sound").join("speech");
        std::fs::create_dir_all(&speech).unwrap();
        std::fs::write(speech.join("cutrohengrf001.mp3"), b"not really audio").unwrap();
        let found = state.speech_found(3107, "cutrohenGrf001");
        assert_eq!(found.as_deref(), Some("sound/speech/cutrohengrf001.mp3"));
        assert!(state.speech_found(3107, "nobodyhome").is_none());
        assert!(state
            .speech_files()
            .contains(&"sound/speech/cutrohengrf001.mp3".to_string()));
    }

    #[test]
    fn tracks_and_labels_read_from_words() {
        assert_eq!(parse_track("camera").unwrap(), TrackKind::Camera);
        assert_eq!(parse_track("actor:3107").unwrap(), TrackKind::Actor(3107));
        assert_eq!(parse_track("npc12").unwrap(), TrackKind::Actor(12));
        assert_eq!(parse_track("avatar").unwrap(), TrackKind::Actor(0));
        assert!(parse_track("nonsense").is_err());
        let mut names = BTreeMap::new();
        names.insert(3107, "Rohen".to_string());
        assert_eq!(npc_label(&names, 3107), "Rohen (3107)");
        assert_eq!(npc_label(&names, 0), "avatar (0)");
        assert_eq!(npc_label(&names, 8), "npc 8");
        assert_eq!(language_label(1), "English");
    }

    /// The panels draw headless over a fresh scene without panicking, on both pages.
    #[test]
    fn the_panels_lay_out_headless() {
        let (mut state, _) = fixture("ui");
        state
            .add_block("LookAtDirection", TrackKind::Actor(5), 30)
            .unwrap();
        let ctx = egui::Context::default();
        for panel in [Panel::Blocks, Panel::Settings] {
            state.author.panel = panel;
            let mut output = ctx.run_ui(egui::RawInput::default(), |ui| {
                timeline_panel(ui, &mut state);
                right_bar(ui, &mut state);
            });
            output.textures_delta.clear();
        }
        state.author.query = "walk".to_string();
        state.author.panel = Panel::Blocks;
        let mut output = ctx.run_ui(egui::RawInput::default(), |ui| right_bar(ui, &mut state));
        output.textures_delta.clear();
    }
}
