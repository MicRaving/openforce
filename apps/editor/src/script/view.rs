// SPDX-License-Identifier: GPL-3.0-or-later
//! The script editor's egui surface: the mod-first script tree, the code view with line numbers,
//! the Ctrl+Space completion list, find and replace, go to line, and the file's inspector.
//!
//! The editor's state lives in [`ScriptEditState`]; [`show`] draws it into a `Ui` and applies what
//! the user did. The text widget works on a copy of the buffer's text each frame; a changed copy
//! goes back through [`Buffer::set_text`], which keeps undo steps sensible. Carets are byte offsets
//! in the state and character indices in egui; [`char_to_byte`] and [`byte_to_byte`] convert.
//!
//! The tree draws on the mod's `script/` folder (editable) and the install's `script/` folder
//! (read-only, see [`super::sources`]): the mod's scripts come first, the game's below, and each
//! side of an override says so. Typing in a game script makes the mod's own copy in one step
//! ([`ScriptEditState::apply_typed`]) — there is no separate copy verb.
//!
//! Syntax findings are not drawn here: the editor feeds the one Problems service
//! (`script::check::problems`, UX-04) and the dock lists them. Undo and redo are the project
//! History's (UX-06): the view reports the key or button and the shell routes it, so one edit is
//! one named step and the editor has no undo row of its own.
//!
//! Keyboard shortcuts are taken from egui before the text widget sees them ([`super::keys`]). The
//! syntax check runs on save and once the text has been still for [`IDLE_CHECK`].

use super::api::{prefix_at, ApiEntry, ApiIndex};
use super::blocks::{BlockView, Mode};
use super::buffer::Buffer;
use super::check::{check as check_text, Problem};
use super::highlight::{layout_job, Palette};
use super::keys::{self, Shortcut};
use super::sources::{self, Origin, ScriptFile, Sources, TreeRow, TreeSection};
use crate::ui::history::{Hook, Owner};
use crate::ui::icons::Icon;
use crate::ui::style::{self, EMBER_FORGE};
use crate::ui::widgets::{self, BadgeTone, ButtonKind, ListRow, PaneSide};
use egui::text::CCursor;
use egui::text_edit::TextEditState;
use egui::text_selection::CCursorRange;
use egui::{FontId, Id, Key, Modifiers, RichText, ScrollArea, TextEdit, Ui};
use std::ops::Range;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

/// How many completions the list offers at once.
const COMPLETION_LIMIT: usize = 12;
/// How long the text must stay unchanged before the syntax check runs.
pub const IDLE_CHECK: Duration = Duration::from_millis(500);
/// The tree's pane width, points.
const LIST_WIDTH: f32 = 264.0;
/// The inspector's pane width, points.
const INSPECTOR_WIDTH: f32 = 280.0;

/// A text field the editor can send the keyboard to.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Focus {
    Find,
    GoTo,
}

impl Focus {
    /// The egui id of the field, fixed so the shortcut can name it.
    pub fn id(self) -> Id {
        match self {
            Focus::Find => Id::unique("script-find-text"),
            Focus::GoTo => Id::unique("script-goto-text"),
        }
    }
}

/// What the section asked the shell for this frame. Undo and redo belong to the project History
/// (one edit is one named step), and `save` is the toolbar's button for the editor's one project
/// Save (Ctrl+S itself never reaches this view: the command registry answers it). The
/// Problems button shows the one Problems service in the dock; the view keeps no console of its
/// own.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Actions {
    pub undo: bool,
    pub redo: bool,
    pub save: bool,
    pub problems: bool,
}

impl Actions {
    fn merge(&mut self, other: Actions) {
        self.undo |= other.undo;
        self.redo |= other.redo;
        self.save |= other.save;
        self.problems |= other.problems;
    }
}

/// Everything the script editor shows and remembers between frames.
pub struct ScriptEditState {
    /// Other editable folders, such as the project's `scripts/`.
    pub roots: Vec<PathBuf>,
    /// The mod's `script/` folder (editable), from [`ScriptEditState::set_sources`].
    mod_root: Option<PathBuf>,
    /// The install's `script/` folder (read-only base), from [`ScriptEditState::set_sources`].
    base_root: Option<PathBuf>,
    /// The install's official Lua text (`modding/Original Scripts/script`), read-only.
    official_root: Option<PathBuf>,
    /// The install folder: every file under it is read-only unless the mod holds it.
    install_root: Option<PathBuf>,
    pub files: Vec<ScriptFile>,
    /// The list as the tree draws it (the mod's section first), rebuilt with [`Self::files`].
    tree: Vec<TreeSection>,
    /// The folders the user opened or closed against the tree's default (EDAUD-43: the tree
    /// draws only its visible rows, so its open state is the view's own).
    folder_toggles: Vec<(Origin, String, bool)>,
    /// The tree's filter text.
    pub filter: String,
    pub buffer: Buffer,
    /// Which view the editor's main pane shows: the text (M-E2) or the blocks (M-E7).
    pub mode: Mode,
    /// The block tree of the buffer, with the text it was parsed from.
    pub blocks: BlockView,
    pub api: ApiIndex,
    pub problems: Vec<Problem>,
    pub completions: Vec<ApiEntry>,
    pub status: String,
    pub find_open: bool,
    /// A Find command asked the Find field to take the keyboard (EDAUD-29).
    focus_find: bool,
    pub find_text: String,
    pub replace_text: String,
    pub case_sensitive: bool,
    pub goto_text: String,
    /// The open script is an install script: it can be read and copied, never changed. Typing in it
    /// makes the mod's copy (`apply_typed`), which is editable.
    pub readonly: bool,
    /// The project History's hook: one step per undo entry (a typed run is one step).
    pub steps: Hook,
    /// The running background scan of the mod's own scripts (EDAUD-32): its results arrive on
    /// a channel the shell polls; `None` when no scan was asked for.
    scan: Option<std::sync::mpsc::Receiver<Vec<super::scan::FileCheck>>>,
    /// The last finished scan's findings.
    scan_rows: Vec<super::scan::FileCheck>,
    /// Bumped when the scanned content can have changed (a rescan, a save): the shell starts a
    /// new scan when it differs.
    scan_serial: u64,
    /// A second script the user asked to open while the buffer has unsaved changes (EDAUD-05):
    /// the shell raises the save-first question and answers it, then opens this one.
    pending_open: Option<PathBuf>,
    /// The buffer's commit count the hook has already noted.
    commits_seen: u64,
    /// A counter that changes whenever a different script is opened: the shell forgets the
    /// earlier Scripts steps with it (their buffer is gone).
    load_serial: u64,
    /// When the text last changed. The syntax check runs once it has been still for [`IDLE_CHECK`].
    edited_at: Option<Instant>,
    /// The caret's byte offset as of the last frame.
    cursor: usize,
    /// A caret to place at the start of the next frame.
    place_cursor: Option<usize>,
    /// A selection to make at the start of the next frame.
    select: Option<Range<usize>>,
    /// A line the code view must bring into sight on its next draw (1-based): the Go-to-line box
    /// and a scripted `scripts:goto=` both set it, so a capture can show the line a step reached
    /// (a typed line at the end of a long script is otherwise below the view).
    scroll_to: Option<usize>,
    /// What the code view last drew. The shell's `script.first_line`/`script.reveals` probes read
    /// it: a scenario proves the line it typed is on screen, not merely in the buffer.
    pub code_view: Option<CodeView>,
}

/// What the code view last drew: the scroll offset, the visible height, one row's height, the
/// content's height and the buffer's line count. The probes `script.first_line`,
/// `script.last_line` and `script.reveals` are its answers, so "the capture shows the line the
/// step typed" is a state a run can check without an eye.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct CodeView {
    /// Points scrolled from the content's top.
    pub offset: f32,
    /// The visible height, points.
    pub height: f32,
    /// One row's height, points.
    pub row: f32,
    /// The content's height, points.
    pub content: f32,
    /// Lines in the buffer.
    pub lines: usize,
}

impl CodeView {
    /// The 1-based lines on screen. At the bottom of a long script the last line is the buffer's
    /// last one, whatever the row-height rounding says.
    pub fn visible(&self) -> (usize, usize) {
        if self.row <= 0.0 || self.height <= 0.0 || self.lines == 0 {
            return (0, 0);
        }
        let first = ((self.offset / self.row).floor().max(0.0) as usize + 1).min(self.lines);
        let last =
            (((self.offset + self.height) / self.row).floor() as usize).clamp(first, self.lines);
        (first, last)
    }

    /// Whether `line` (1-based) is on screen.
    pub fn shows(&self, line: usize) -> bool {
        let (first, last) = self.visible();
        first > 0 && (first..=last).contains(&line)
    }
}

impl ScriptEditState {
    /// A state with `roots` scanned for scripts and an empty, untitled buffer. No mod and no
    /// install are set; [`ScriptEditState::set_sources`] adds them.
    pub fn new(roots: Vec<PathBuf>) -> Self {
        let mut state = ScriptEditState {
            roots,
            mod_root: None,
            base_root: None,
            official_root: None,
            install_root: None,
            files: Vec::new(),
            tree: Vec::new(),
            folder_toggles: Vec::new(),
            filter: String::new(),
            buffer: Buffer::new(),
            mode: Mode::Code,
            blocks: BlockView::new(),
            api: ApiIndex::new(),
            problems: Vec::new(),
            completions: Vec::new(),
            status: String::new(),
            find_open: false,
            focus_find: false,
            find_text: String::new(),
            replace_text: String::new(),
            case_sensitive: false,
            goto_text: String::new(),
            readonly: false,
            steps: Hook::new(),
            commits_seen: 0,
            load_serial: 0,
            edited_at: None,
            scan: None,
            scan_rows: Vec::new(),
            scan_serial: 0,
            pending_open: None,
            cursor: 0,
            place_cursor: None,
            select: None,
            scroll_to: None,
            code_view: None,
        };
        state.rescan();
        state
    }

    /// Bind the list to a mod and an install: the mod's `script/` folder is editable, the
    /// install's `script/` folder is read-only. Either may be absent.
    pub fn set_sources(&mut self, mod_dir: Option<&Path>, install: Option<&Path>) {
        self.mod_root = mod_dir.map(|d| d.join("script"));
        self.base_root = install.map(|d| d.join("script"));
        // The official Lua text: the setup's `resources\scripts`, else the modding kit's tree
        // (`install::lua_text_root`). Both carry `script\` and `object\`.
        self.official_root = install.and_then(crate::install::lua_text_root);
        self.install_root = install.map(Path::to_path_buf);
        self.rescan();
        // A script opened before the sources were bound (a scripted run does that) is judged
        // again now, so an install script is read-only whichever came first.
        if let Some(path) = self.buffer.path().map(Path::to_path_buf) {
            self.readonly = self.sources().origin_of(&path) == Origin::Base;
        }
    }

    /// The folders the list is built from, as the sources module reads them.
    fn sources(&self) -> Sources {
        Sources {
            mod_root: self.mod_root.clone(),
            base_root: self.base_root.clone(),
            extra: self.roots.clone(),
            official_root: self.official_root.clone(),
            install_root: self.install_root.clone(),
        }
    }

    /// Scan the folders again (a file was added or removed).
    pub fn rescan(&mut self) {
        self.files = self.sources().list();
        self.tree = sources::tree_of(&self.files);
        // The file list changed: the background scan's set is stale (EDAUD-32).
        self.scan_serial = self.scan_serial.wrapping_add(1);
    }

    /// Bumped whenever the scanned content can have changed: a rescan, or a save that wrote a
    /// file (EDAUD-32). The shell starts a new background scan when it differs from the last
    /// one it started.
    pub fn scan_serial(&self) -> u64 {
        self.scan_serial
    }

    /// Start the background scan over the mod's own scripts (EDAUD-32). Called by the shell when
    /// the scan serial changes; the results arrive on the channel this stores.
    pub fn start_scan(&mut self) {
        let files = self
            .files
            .iter()
            .filter(|file| file.origin == sources::Origin::Mod)
            .map(|file| (file.label.clone(), file.path.clone()))
            .collect::<Vec<_>>();
        self.scan = Some(super::scan::spawn(files));
    }

    /// Take a finished scan's results, when the worker sent them this frame.
    pub fn poll_scan(&mut self) {
        let Some(scan) = &self.scan else {
            return;
        };
        if let Ok(rows) = scan.try_recv() {
            self.scan_rows = rows;
            self.scan = None;
        }
    }

    /// The scanned files' findings, except the open buffer's file: its rows are the live idle
    /// check's (EDAUD-32).
    pub fn scan_rows(&self) -> &[super::scan::FileCheck] {
        &self.scan_rows
    }

    /// The tree: the mod's scripts first, the game's below, each grouped by folder.
    pub fn tree(&self) -> &[TreeSection] {
        &self.tree
    }

    /// Open or close a folder of the tree against its default (a click on its row).
    pub fn set_folder_open(&mut self, origin: Origin, name: &str, open: bool) {
        self.folder_toggles
            .retain(|(at, folder, _)| !(*at == origin && folder == name));
        self.folder_toggles.push((origin, name.to_string(), open));
    }

    /// Changes whenever a different script is opened. The shell forgets the project History's
    /// Scripts steps when it does.
    pub fn load_serial(&self) -> u64 {
        self.load_serial
    }

    /// Take the steps the buffer committed since the shell last drained them (once per frame).
    pub fn take_steps(&mut self) -> Vec<crate::ui::history::Step> {
        self.steps.take()
    }

    /// The user asked to open `path` (a click in the tree). With unsaved changes this does not
    /// refuse any more: the save-first question (Save, Discard or Cancel) takes the answer and
    /// `open_now` then opens the file (EDAUD-05).
    pub fn open_requested(&mut self, path: &Path) {
        if self.buffer.is_dirty() {
            self.pending_open = Some(path.to_path_buf());
            self.status =
                "Unsaved changes in this script: Save, Discard or Cancel first".to_string();
            return;
        }
        self.open(path);
    }

    /// The asked-for open the guard is about; taken once.
    pub fn take_pending_open(&mut self) -> Option<PathBuf> {
        self.pending_open.take()
    }

    /// Open the script the guard let through: the buffer was saved or discarded, so the dirty
    /// check has had its answer (EDAUD-05).
    pub fn open_now(&mut self, path: &Path) {
        self.pending_open = None;
        self.open_inner(path);
    }

    /// Open `path` in the editor. Refused while the current script has unsaved changes (the
    /// programmatic callers keep that contract; the user's click goes through
    /// [`Self::open_requested`]). An install script opens read-only.
    pub fn open(&mut self, path: &Path) -> bool {
        if self.buffer.is_dirty() {
            self.status = "Save the current script before opening another".to_string();
            return false;
        }
        self.open_inner(path)
    }

    fn open_inner(&mut self, path: &Path) -> bool {
        match Buffer::open(path) {
            Ok(buffer) => {
                self.readonly = self.sources().origin_of(path) == Origin::Base;
                let encoding = buffer.encoding();
                self.buffer = buffer;
                self.completions.clear();
                self.edited_at = None;
                self.place_cursor = Some(0);
                self.commits_seen = self.buffer.commits();
                // A different script has no earlier stack: a step noted but not drained names a
                // buffer that is gone, and the shell forgets the recorded ones by the serial.
                self.steps = Hook::new();
                self.load_serial = self.load_serial.saturating_add(1);
                self.refresh_problems();
                self.status = if self.readonly {
                    format!(
                        "Opened {} from the game (read-only); type in it to make it your mod's",
                        self.buffer.file_name(),
                    )
                } else {
                    format!("Opened {} ({})", self.buffer.file_name(), encoding.label())
                };
                true
            }
            Err(e) => {
                self.status = e.to_string();
                false
            }
        }
    }

    /// Make the open game script the mod's own: copy it to the same relative path under the mod's
    /// `script/` folder and open the copy, which then shadows the base script in the game. The
    /// copy is the file's to write at Save (UX-07).
    ///
    /// The toolbar has no button for this any more: the first typed key does it
    /// ([`Self::apply_typed`]).
    pub fn override_open_script(&mut self) -> bool {
        if !self.readonly {
            self.status = "This script is already your mod's".to_string();
            return false;
        }
        let Some(base) = self.buffer.path().map(Path::to_path_buf) else {
            self.status = "No script is open".to_string();
            return false;
        };
        match self.sources().override_base(&base) {
            Ok(target) => {
                self.rescan();
                let opened = self.open(&target);
                if opened {
                    self.status = format!(
                        "Made {} your mod's copy; it now runs in place of the game's script",
                        self.buffer.file_name()
                    );
                }
                opened
            }
            Err(e) => {
                self.status = e;
                false
            }
        }
    }

    /// Apply the text the code view now shows, as the user's typing or paste: the first change in a
    /// game script makes the mod's copy and lands on it. One committed edit is one undo entry and
    /// one project History step. A game script the mod already overrides is not written over: its
    /// copy is opened instead, because the typed text is based on the game's file, not the copy's.
    pub fn apply_typed(&mut self, text: String) -> bool {
        if !self.make_editable() {
            return false;
        }
        self.apply_change(text, "typed")
    }

    /// Save the buffer and re-check it. An install script is refused: it is read-only. A buffer
    /// with no change writes nothing, so one Save writes a file once.
    pub fn save(&mut self) {
        if self.readonly {
            self.status = "This is a game script, read-only. Type in it to make it your mod's copy"
                .to_string();
            return;
        }
        if !self.buffer.is_dirty() {
            self.status = format!("{} has no changes to save", self.buffer.file_name());
            return;
        }
        match self.buffer.save() {
            Ok(()) => {
                self.edited_at = None;
                // The file's content changed on disk: the background scan re-checks it
                // (EDAUD-32).
                self.scan_serial = self.scan_serial.wrapping_add(1);
                let held = self.buffer.path().is_some_and(crate::staged::holds);
                self.status = if held {
                    format!(
                        "Saved {} into the mod; the project Save writes it",
                        self.buffer.file_name()
                    )
                } else {
                    format!("Saved {}", self.buffer.file_name())
                };
                self.refresh_problems();
            }
            Err(e) => self.status = e.to_string(),
        }
    }

    /// Whether the open script has a change the project Save still has to write: typed in the
    /// buffer, or held for the mod's folder.
    pub fn waits_for_save(&self) -> bool {
        !self.readonly
            && (self.buffer.is_dirty() || self.buffer.path().is_some_and(crate::staged::is_pending))
    }

    /// The project Save wrote the open script to disk: say so (the buffer's own save only held
    /// it for that moment).
    pub fn written_by_project_save(&mut self) {
        self.status = format!("Saved {} with the project", self.buffer.file_name());
    }

    /// Write the block tree's text into the buffer, so an edit made in the block view is the same
    /// kind of change a keystroke in the code view is: one step of the buffer's undo history, and
    /// the next frame's syntax check. Returns whether the buffer changed.
    pub fn commit_block_edits(&mut self) -> bool {
        let text = self.blocks.print();
        if !self.apply_change(text.clone(), "block edit") {
            return false;
        }
        self.blocks.adopt(text);
        self.status = "Block edit applied to the script".to_string();
        true
    }

    /// Run the syntax check on the buffer and update the findings the Problems service reads.
    pub fn refresh_problems(&mut self) {
        let name = self.buffer.file_name();
        self.problems = check_text(&name, self.buffer.text());
    }

    /// Note that the text changed: the syntax check waits until the text has been still for
    /// [`IDLE_CHECK`].
    pub fn mark_edited(&mut self) {
        self.edited_at = Some(Instant::now());
    }

    /// The idle check, given the current time. Once the text has been still for [`IDLE_CHECK`],
    /// the syntax check runs and this returns `None`. Until then it returns how long to wait.
    pub fn tick_idle(&mut self, now: Instant) -> Option<Duration> {
        let since = self.edited_at?;
        let waited = now.saturating_duration_since(since);
        if waited >= IDLE_CHECK {
            self.edited_at = None;
            self.refresh_problems();
            None
        } else {
            Some(IDLE_CHECK - waited)
        }
    }

    /// Carry out a keyboard shortcut: the editor's own fields are focused here, and undo, redo and
    /// save are reported to the shell, which routes them (the project History owns the first two).
    /// EDAUD-29: the Find command opens the Find bar and focuses its field.
    pub fn request_find(&mut self) {
        self.find_open = true;
        self.focus_find = true;
    }

    pub fn run_shortcut(&mut self, shortcut: Shortcut) -> (Actions, Option<Focus>) {
        let mut actions = Actions::default();
        let focus = match shortcut {
            Shortcut::Undo => {
                actions.undo = true;
                None
            }
            Shortcut::Redo => {
                actions.redo = true;
                None
            }
            Shortcut::Find => {
                self.find_open = true;
                Some(Focus::Find)
            }
            Shortcut::GoTo => Some(Focus::GoTo),
        };
        (actions, focus)
    }

    /// Undo one step of the buffer (the project History's undo routed here). An install script has
    /// no steps to undo. Notes nothing: an undo is not an edit.
    pub fn undo(&mut self) -> bool {
        if self.readonly {
            return false;
        }
        let done = self.buffer.undo();
        if done {
            self.mark_edited();
        }
        done
    }

    /// Redo one undone step of the buffer.
    pub fn redo(&mut self) -> bool {
        if self.readonly {
            return false;
        }
        let done = self.buffer.redo();
        if done {
            self.mark_edited();
        }
        done
    }

    /// Move the caret to the start of `line` (1-based) and bring that line into sight. Returns
    /// false when the text is shorter.
    pub fn go_to_line(&mut self, line: usize) -> bool {
        match self.buffer.line_offset(line) {
            Some(off) => {
                self.place_cursor = Some(off);
                self.select = None;
                self.scroll_to = Some(line);
                true
            }
            None => {
                self.status = format!("The script has {} lines", self.buffer.line_count());
                false
            }
        }
    }

    /// The caret's 1-based line: what the code view's cursor sits on (`script.cursor_line`).
    pub fn cursor_line(&self) -> usize {
        self.buffer.line_col(self.cursor).0
    }

    /// The mod's copy of the open game script, when one already exists (a script the mod
    /// overrides): the tree lists it as the row that runs.
    fn existing_mod_copy(&self) -> Option<PathBuf> {
        let base = self.buffer.path()?;
        let target = self.sources().mod_copy_path(base).ok()?;
        crate::staged::is_file(&target).then_some(target)
    }

    /// Make sure the open script can be changed, copying a game script into the mod when it
    /// cannot. A game script the mod already overrides opens its copy instead (writing
    /// game-derived text over the copy would lose the copy's own changes).
    /// Returns whether the buffer is editable now; the status says why when it is not.
    fn make_editable(&mut self) -> bool {
        if !self.readonly {
            return true;
        }
        if let Some(copy) = self.existing_mod_copy() {
            if self.open(&copy) {
                self.status = format!(
                    "Your mod already overrides this script: editing {} (the game's copy is \
                     read-only)",
                    self.buffer.file_name()
                );
            }
            return false;
        }
        self.override_open_script()
    }

    /// One committed change of the buffer: the idle check, and one History step for the undo entry
    /// it pushed (a typing run is one entry, so it is one step).
    fn apply_change(&mut self, text: String, what: &str) -> bool {
        if !self.buffer.set_text(text) {
            return false;
        }
        self.completions.clear();
        self.mark_edited();
        self.note_edit(what);
        true
    }

    /// Completions for the word before the caret.
    fn complete_at_caret(&mut self) {
        let prefix = prefix_at(self.buffer.text(), self.cursor);
        self.completions = self
            .api
            .complete(prefix, COMPLETION_LIMIT)
            .into_iter()
            .cloned()
            .collect();
    }

    /// Insert `name` in place of the word before the caret and put the caret after it.
    fn insert_completion(&mut self, name: &str) {
        self.completions.clear();
        if !self.make_editable() {
            return;
        }
        let caret = self.cursor;
        let prefix_len = prefix_at(self.buffer.text(), caret).len();
        let start = caret - prefix_len;
        if self.buffer.replace_one(start..caret, name) {
            self.place_cursor = Some(start + name.len());
            self.mark_edited();
            self.note_edit("completion");
        }
    }

    /// Find the next match from the caret and select it.
    fn find_next(&mut self) {
        if self.find_text.is_empty() {
            self.status = "Type what to find".to_string();
            return;
        }
        match self
            .buffer
            .find_next(&self.find_text, self.cursor, self.case_sensitive)
        {
            Some(r) => {
                let line = self.buffer.line_col(r.start).0;
                self.status = format!("Found at line {line}");
                self.select = Some(r);
            }
            None => self.status = format!("No match for {:?}", self.find_text),
        }
    }

    /// Replace the match at or after the caret, then move on.
    fn replace_next(&mut self) {
        let Some(r) = self
            .buffer
            .find_next(&self.find_text, self.cursor, self.case_sensitive)
        else {
            self.status = "No match to replace".to_string();
            return;
        };
        if !self.make_editable() {
            return;
        }
        let end = r.start + self.replace_text.len();
        if self.buffer.replace_one(r, &self.replace_text) {
            self.place_cursor = Some(end);
            self.mark_edited();
            self.note_edit("replaced");
        }
    }

    fn replace_all(&mut self) {
        if self
            .buffer
            .find_all(&self.find_text, self.case_sensitive)
            .is_empty()
        {
            self.status = "No match to replace".to_string();
            return;
        }
        if !self.make_editable() {
            return;
        }
        let n = self
            .buffer
            .replace_all(&self.find_text, &self.replace_text, self.case_sensitive);
        self.status = format!(
            "Replaced {n} occurrence{}",
            crate::ui::widgets::plural_suffix(n)
        );
        self.mark_edited();
        self.note_edit("replaced");
    }

    /// Note the entry a buffer call just pushed (a replace or a completion), if it is a new one.
    fn note_edit(&mut self, what: &str) {
        let commits = self.buffer.commits();
        if commits != self.commits_seen {
            self.commits_seen = commits;
            self.steps.note(
                Owner::Scripts,
                format!("{}: {what}", self.buffer.file_name()),
            );
        }
    }
    fn take_caret(&mut self) -> Option<Range<usize>> {
        if let Some(sel) = self.select.take() {
            return Some(sel);
        }
        self.place_cursor.take().map(|off| off..off)
    }
}

impl ScriptEditState {
    /// One step of the block view's own vocabulary, for a scripted capture:
    /// `filter=TEXT` (the bar's search), `insert=NAME` (a call, as the bar inserts it),
    /// `preset=TITLE` (a pattern of the bar), `pick=FIELD` (open a field's catalogue picker),
    /// `rename=OLD,NEW` (rename a variable).
    pub fn apply_blocks_step(&mut self, text: &str) -> Result<(), String> {
        let (key, rest) = text.split_once('=').ok_or_else(|| {
            format!("blocks needs key=value (filter, insert, preset, pick, rename): '{text}'")
        })?;
        let editable = !self.readonly;
        match key.trim() {
            "filter" => {
                self.blocks.bar_search = rest.trim().to_string();
                Ok(())
            }
            "insert" if editable => {
                self.blocks.sync(self.buffer.text());
                self.blocks.insert_named(&self.api, rest.trim());
                self.commit_block_edits();
                Ok(())
            }
            "preset" if editable => {
                self.blocks.sync(self.buffer.text());
                self.blocks.insert_preset(rest.trim());
                self.commit_block_edits();
                Ok(())
            }
            "pick" => {
                self.blocks.open_picker_on(rest.trim());
                Ok(())
            }
            "rename" if editable => {
                let (old, new) = rest
                    .split_once(',')
                    .ok_or_else(|| format!("rename needs OLD,NEW: '{text}'"))?;
                self.blocks.sync(self.buffer.text());
                if self.blocks.rename_variable(old.trim(), new.trim()) {
                    self.commit_block_edits();
                    Ok(())
                } else {
                    Err(format!("rename: '{old}' is not a variable of this script"))
                }
            }
            "insert" | "preset" | "rename" => {
                Err("the script is read-only: type in it to make it your mod's copy".to_string())
            }
            other => Err(format!(
                "unknown blocks key '{other}' (filter, insert, preset, pick, rename)"
            )),
        }
    }
}

impl ScriptEditState {
    /// One step of the section's own vocabulary for a scripted capture (`scripts:STEP`):
    /// `open=PATH` (the tab's file list opens it), `type=TEXT` (a line appended as typing does,
    /// so a game script becomes the mod's copy), `check` (run the idle check now), `save`,
    /// `mode=code|blocks`, `filter=TEXT` (the tree's search). Undo and redo are the shell's: the
    /// project History routes them, so they are not here.
    pub fn apply_step(&mut self, text: &str) -> Result<(), String> {
        let (key, rest) = text.split_once('=').unwrap_or((text, ""));
        match key.trim().to_ascii_lowercase().as_str() {
            "open" | "select" => {
                let path = Path::new(rest.trim());
                if self.open(path) {
                    Ok(())
                } else {
                    Err(self.status.clone())
                }
            }
            "type" => {
                let mut typed = self.buffer.text().to_string();
                if !typed.is_empty() && !typed.ends_with('\n') {
                    typed.push('\n');
                }
                typed.push_str(rest);
                if self.apply_typed(typed) {
                    self.status = format!("Typed into {}", self.buffer.file_name());
                    Ok(())
                } else {
                    Err(self.status.clone())
                }
            }
            "check" => {
                self.refresh_problems();
                self.status = if self.problems.is_empty() {
                    "Syntax OK".to_string()
                } else {
                    format!(
                        "{} problem{}: the Problems dock lists them",
                        self.problems.len(),
                        crate::ui::widgets::plural_suffix(self.problems.len())
                    )
                };
                Ok(())
            }
            "save" => {
                self.save();
                Ok(())
            }
            "mode" => match rest.trim().to_ascii_lowercase().as_str() {
                "code" => {
                    self.mode = Mode::Code;
                    Ok(())
                }
                "blocks" => {
                    self.mode = Mode::Blocks;
                    Ok(())
                }
                other => Err(format!("mode needs code or blocks: '{other}'")),
            },
            "filter" => {
                self.filter = rest.trim().to_string();
                Ok(())
            }
            // `scripts:goto=42` or `scripts:goto=end`: the Go-to-line box's own rule, so a
            // capture shows the line a step reached (a typed line at the end is otherwise below
            // the view; `script.reveals` proves it is on screen).
            "goto" => {
                let line = if rest.trim().eq_ignore_ascii_case("end") {
                    self.buffer.line_count()
                } else {
                    rest.trim().parse::<usize>().map_err(|_| {
                        format!(
                            "scripts:goto needs a line number or 'end': '{}'",
                            rest.trim()
                        )
                    })?
                };
                if self.go_to_line(line) {
                    Ok(())
                } else {
                    Err(self.status.clone())
                }
            }
            other => Err(format!(
                "unknown scripts key '{other}' (open, type, check, save, mode, filter, goto)"
            )),
        }
    }
}

/// Draw the script editor into `ui`. `catalog` is the game's catalogue, which the block view's
/// id pickers search (it may be empty when no install is bound).
pub fn show(
    ui: &mut Ui,
    state: &mut ScriptEditState,
    catalog: &crate::catalog::Catalog,
) -> Actions {
    let mut actions = Actions::default();
    for shortcut in take_shortcuts(ui) {
        let (wanted, focus) = state.run_shortcut(shortcut);
        actions.merge(wanted);
        if let Some(focus) = focus {
            ui.memory_mut(|m| m.request_focus(focus.id()));
        }
    }
    if let Some(wait) = state.tick_idle(Instant::now()) {
        ui.ctx().request_repaint_after(wait);
    }
    toolbar(ui, state, &mut actions);
    if state.find_open {
        find_bar(ui, state);
    }
    ui.separator();
    workspace(ui, state, catalog);
    actions
}

/// Take the editor's shortcut presses out of the input, so the text widget never sees them.
fn take_shortcuts(ui: &mut Ui) -> Vec<Shortcut> {
    let focused = ui.memory(|m| m.focused());
    let in_field = focused.is_some_and(|id| id == Focus::Find.id() || id == Focus::GoTo.id());
    ui.input_mut(|input| {
        keys::consumable()
            .into_iter()
            .filter_map(|(modifiers, key, shortcut)| {
                if keys::left_to_field(shortcut, in_field) {
                    return None;
                }
                input.consume_key(modifiers, key).then_some(shortcut)
            })
            .collect()
    })
}

fn toolbar(ui: &mut Ui, state: &mut ScriptEditState, actions: &mut Actions) {
    let theme = style::theme(ui.ctx());
    ui.horizontal(|ui| {
        let icon = if state.readonly {
            Icon::Lock
        } else {
            Icon::Scripts
        };
        ui.label(icon.rich(style::ICON, theme.dim));
        let mut title = state.buffer.file_name();
        if state.buffer.is_dirty() {
            title.push_str(" *");
        }
        if state.readonly {
            title.push_str(" (game, read-only)");
        }
        ui.strong(title);
        let pending = state.waits_for_save();
        // One Save button per screen (EDAUD-07): the title bar's Save (Ctrl+S) writes this
        // script with every other change; here it is only named.
        if pending {
            widgets::badge(ui, BadgeTone::Warn, "waits for Save (Ctrl+S)").on_hover_text(
                "The title bar's one Save (Ctrl+S) writes this script with every other change",
            );
        }
        ui.separator();
        widgets::segmented(
            ui,
            &mut state.mode,
            &[Mode::Code, Mode::Blocks],
            |mode| match mode {
                Mode::Code => "Code".to_string(),
                Mode::Blocks => "Blocks".to_string(),
            },
        );
        if widgets::chip(ui, "Find", state.find_open)
            .on_hover_text("Find and replace (Ctrl+F)")
            .clicked()
        {
            state.find_open = !state.find_open;
            if !state.find_open {
                state.select = None;
            }
        }
        ui.label(RichText::new("Go to line").color(theme.dim));
        let goto = ui.add(
            crate::ui::widgets::line_edit(&mut state.goto_text)
                .id(Focus::GoTo.id())
                .desired_width(56.0)
                .hint_text("n"),
        );
        if goto.lost_focus() && ui.input(|i| i.key_pressed(Key::Enter)) {
            if let Ok(line) = state.goto_text.trim().parse::<usize>() {
                state.go_to_line(line);
            } else {
                state.status = "Type a line number".to_string();
            }
        }
        // The one Problems service (UX-04) lists the syntax findings: the dock, never a box here.
        let opens_script = state.buffer.path().is_some() || !state.buffer.text().is_empty();
        if opens_script {
            ui.separator();
            if state.problems.is_empty() {
                widgets::badge(ui, BadgeTone::Ok, "Syntax OK");
            } else {
                widgets::badge(
                    ui,
                    BadgeTone::Error,
                    &format!(
                        "{} syntax problem{}",
                        state.problems.len(),
                        crate::ui::widgets::plural_suffix(state.problems.len())
                    ),
                )
                .on_hover_text(
                    "The Problems dock lists them with their lines; Go opens one in this editor",
                );
                if widgets::button(
                    ui,
                    ButtonKind::Ghost,
                    Some(Icon::Alert),
                    "Show in Problems",
                    true,
                    "Show the one Problems list in the bottom dock (Ctrl+Shift+P)",
                )
                .clicked()
                {
                    actions.problems = true;
                }
            }
        }
    });
}

fn find_bar(ui: &mut Ui, state: &mut ScriptEditState) {
    let theme = style::theme(ui.ctx());
    ui.horizontal(|ui| {
        ui.label(Icon::Search.rich(style::ICON, theme.dim));
        ui.label(RichText::new("Find").color(theme.dim));
        let find = ui.add(
            crate::ui::widgets::line_edit(&mut state.find_text)
                .id(Focus::Find.id())
                .desired_width(160.0),
        );
        if state.focus_find {
            find.request_focus();
            state.focus_find = false;
        }
        ui.label(RichText::new("Replace").color(theme.dim));
        ui.add(crate::ui::widgets::line_edit(&mut state.replace_text).desired_width(160.0));
        if widgets::chip(ui, "Case", state.case_sensitive)
            .on_hover_text("Match upper and lower case")
            .clicked()
        {
            state.case_sensitive = !state.case_sensitive;
        }
        let enter = find.lost_focus() && ui.input(|i| i.key_pressed(Key::Enter));
        let next = widgets::button(
            ui,
            ButtonKind::Default,
            None,
            "Next",
            true,
            "Go to the next match (Enter in the Find field)",
        );
        if next.clicked() || enter {
            state.find_next();
        }
        if widgets::button(
            ui,
            ButtonKind::Default,
            None,
            "Replace",
            true,
            "Replace the selected match and go to the next one",
        )
        .clicked()
        {
            state.replace_next();
        }
        if widgets::button(
            ui,
            ButtonKind::Default,
            None,
            "Replace all",
            true,
            "Replace every match in this script",
        )
        .clicked()
        {
            state.replace_all();
        }
    });
}

/// The three panes: the script tree, the editor and the open script's facts.
fn workspace(ui: &mut Ui, state: &mut ScriptEditState, catalog: &crate::catalog::Catalog) {
    let area = ui.available_rect_before_wrap();
    let width = area.width();
    let list_width = LIST_WIDTH.min(width * 0.32).max(200.0);
    let inspector_width = INSPECTOR_WIDTH.min(width * 0.3).max(200.0);
    let list_rect =
        egui::Rect::from_min_max(area.min, egui::pos2(area.min.x + list_width, area.max.y));
    let inspector_rect = egui::Rect::from_min_max(
        egui::pos2(area.max.x - inspector_width, area.min.y),
        area.max,
    );
    let centre_rect = egui::Rect::from_min_max(
        egui::pos2(list_rect.max.x + style::SPACE_2, area.min.y),
        egui::pos2(inspector_rect.min.x - style::SPACE_2, area.max.y),
    );
    {
        let mut list = ui.new_child(
            egui::UiBuilder::new()
                .max_rect(list_rect)
                .layout(egui::Layout::top_down(egui::Align::Min)),
        );
        list_pane(&mut list, state);
    }
    {
        let mut centre = ui.new_child(
            egui::UiBuilder::new()
                .max_rect(centre_rect)
                .layout(egui::Layout::top_down(egui::Align::Min)),
        );
        centre_pane(&mut centre, state, catalog);
    }
    {
        let mut inspector = ui.new_child(
            egui::UiBuilder::new()
                .max_rect(inspector_rect)
                .layout(egui::Layout::top_down(egui::Align::Min)),
        );
        inspector_pane(&mut inspector, state);
    }
    ui.advance_cursor_after_rect(area);
}

/// The left pane: the search, then the mod's scripts and the game's, by folder.
fn list_pane(ui: &mut Ui, state: &mut ScriptEditState) {
    let mod_count = state
        .tree()
        .first()
        .map(sources::TreeSection::len)
        .unwrap_or(0);
    let base_count = state
        .tree()
        .get(1)
        .map(sources::TreeSection::len)
        .unwrap_or(0);
    let caption = format!("{mod_count} yours · {base_count} game");
    widgets::pane(
        ui,
        PaneSide::List,
        Some(Icon::Scripts),
        "Scripts",
        Some(&caption),
        |ui| {
            ui.horizontal(|ui| {
                let filter =
                    crate::ui::widgets::search_field(ui, &mut state.filter, "Filter scripts");
                // A filter longer than the field is read whole on hover.
                if !state.filter.is_empty() {
                    filter.on_hover_text(&state.filter);
                }
            });
            if widgets::button(
                ui,
                ButtonKind::Ghost,
                Some(Icon::Redo),
                "Rescan",
                true,
                "Read the mod's and the game's script folders again",
            )
            .clicked()
            {
                state.rescan();
            }
            ui.add_space(style::SPACE_1);
            ui.separator();
            let selected = state.buffer.path().map(Path::to_path_buf);
            let mut open = None;
            let mut toggle = None;
            {
                // Only the rows on screen are made (EDAUD-43): the tree is borrowed, never
                // cloned, and the game's ten thousand scripts cost the folders' counts.
                let rows =
                    sources::TreeRows::new(state.tree(), &state.filter, &state.folder_toggles);
                let total = rows.total();
                ScrollArea::vertical()
                    .id_salt("script_tree")
                    .auto_shrink([false, false])
                    .show_rows(ui, style::ROW, total, |ui, range| {
                        for index in range {
                            match rows.row(index) {
                                Some(TreeRow::Heading { origin, count }) => {
                                    heading_row(ui, origin, count);
                                }
                                Some(TreeRow::Empty { origin }) => empty_row(ui, origin),
                                Some(TreeRow::Folder {
                                    origin,
                                    name,
                                    matching,
                                    open: is_open,
                                }) => {
                                    if folder_row(ui, origin, name, matching, is_open) {
                                        toggle = Some((origin, name.to_string(), !is_open));
                                    }
                                }
                                Some(TreeRow::File { origin, file }) => {
                                    let clicked = file_row(ui, origin, file, &selected);
                                    if clicked {
                                        open = Some(file.path.clone());
                                    }
                                }
                                None => {}
                            }
                        }
                    });
            }
            if let Some((origin, name, open)) = toggle {
                state.set_folder_open(origin, &name, open);
            }
            if let Some(path) = open {
                state.open_requested(&path);
            }
        },
    );
}

/// A section's heading: its word and how many scripts it holds.
fn heading_row(ui: &mut Ui, origin: Origin, count: usize) {
    let heading = match origin {
        Origin::Mod => "This mod",
        Origin::Base => "The game",
    };
    let count = count.to_string();
    widgets::list_row(
        ui,
        egui::Id::unique(("script_heading", origin)),
        ListRow {
            badge: Some((&count, BadgeTone::Neutral)),
            ..ListRow::new(heading)
        },
    );
}

/// The hint an empty section shows.
fn empty_row(ui: &mut Ui, origin: Origin) {
    let hint = match origin {
        Origin::Mod => {
            "No scripts of your own yet. Open a game script and type in it: the first change \
             makes your mod's copy."
        }
        Origin::Base => {
            "The game's script folder is not readable here. A packed install keeps its scripts \
             in an archive; the setup's modding kit holds the readable tree."
        }
    };
    widgets::list_row(
        ui,
        egui::Id::unique(("script_empty", origin)),
        ListRow {
            tooltip: Some(hint),
            ..ListRow::new(hint)
        },
    );
}

/// A folder's row: the arrow of its state, its name and the scripts inside. `true` on a click.
fn folder_row(ui: &mut Ui, origin: Origin, name: &str, matching: usize, open: bool) -> bool {
    let count = matching.to_string();
    widgets::list_row(
        ui,
        egui::Id::unique(("script_folder", origin, name)),
        ListRow {
            icon: Some(if open {
                Icon::ChevronDown
            } else {
                Icon::ChevronRight
            }),
            badge: Some((&count, BadgeTone::Neutral)),
            tooltip: Some(if open {
                "Close this folder"
            } else {
                "Open this folder"
            }),
            ..ListRow::new(name)
        },
    )
    .clicked()
}

/// One script's row (the tree's leaf). `true` on a click.
fn file_row(ui: &mut Ui, origin: Origin, file: &ScriptFile, selected: &Option<PathBuf>) -> bool {
    let name = match file.label.rsplit_once(['\\', '/']) {
        Some((_, name)) => name.to_string(),
        None => file.label.clone(),
    };
    let (badge, tooltip) = match (origin, file.overrides, file.shadowed) {
        (Origin::Mod, true, _) => (
            Some(("override", BadgeTone::Accent)),
            format!(
                "{}\nYour copy: the game runs this script in place of its own",
                file.label
            ),
        ),
        (Origin::Base, _, true) => (
            Some(("overridden", BadgeTone::Blue)),
            format!(
                "{}\nGame script, read-only here: your mod's copy runs instead",
                file.label
            ),
        ),
        (Origin::Base, _, false) => (
            None,
            format!(
                "{}\nGame script, read-only: type in it to make your own copy",
                file.label
            ),
        ),
        (Origin::Mod, false, _) => (None, format!("{}\nYour script", file.label)),
    };
    let row = ListRow {
        icon: Some(match origin {
            Origin::Mod => Icon::Scripts,
            Origin::Base => Icon::Lock,
        }),
        selected: selected.as_deref() == Some(file.path.as_path()),
        badge,
        tooltip: Some(tooltip.as_str()),
        ..ListRow::new(&name)
    };
    widgets::list_row(ui, egui::Id::unique(("script_row", file.path.clone())), row).clicked()
}

/// The centre pane: the open script as code or blocks, or the empty state.
fn centre_pane(ui: &mut Ui, state: &mut ScriptEditState, catalog: &crate::catalog::Catalog) {
    let title = state.buffer.file_name();
    let mut caption = String::new();
    if state.buffer.path().is_some() {
        caption.push_str(if state.readonly {
            "game · read-only"
        } else {
            "your mod"
        });
        caption.push_str(" · ");
        caption.push_str(state.buffer.encoding().label());
        caption.push_str(&format!(
            " · {} line{}",
            state.buffer.line_count(),
            crate::ui::widgets::plural_suffix(state.buffer.line_count())
        ));
    }
    widgets::pane(
        ui,
        PaneSide::Centre,
        if state.readonly {
            Some(Icon::Lock)
        } else {
            Some(Icon::Scripts)
        },
        &title,
        (!caption.is_empty()).then_some(caption.as_str()),
        |ui| {
            if state.buffer.path().is_none() && state.buffer.text().is_empty() {
                ui.add_space(style::SPACE_4);
                ui.label(
                    RichText::new("No script is open")
                        .size(style::TITLE)
                        .color(EMBER_FORGE.text),
                );
                ui.add_space(style::SPACE_2);
                ui.label(
                    RichText::new(
                        "Pick a script on the left. A game script is read-only until you type in \
                         it: the first change makes your mod's own copy, which the game then runs \
                         in its place.",
                    )
                    .color(EMBER_FORGE.dim),
                );
                if state.mod_root.is_none() {
                    ui.add_space(style::SPACE_2);
                    ui.label(
                        RichText::new(
                            "No project is open, so there is nowhere to put a copy yet. Open or \
                             create a project first.",
                        )
                        .small()
                        .color(EMBER_FORGE.warn),
                    );
                }
                return;
            }
            if state.mode == Mode::Blocks {
                state.blocks.sync(state.buffer.text());
                if state.blocks.show(ui, !state.readonly, &state.api, catalog) {
                    state.commit_block_edits();
                }
                return;
            }
            code_editor(ui, state);
        },
    );
}

/// The code view: line numbers and the text, with the completion list under it.
fn code_editor(ui: &mut Ui, state: &mut ScriptEditState) {
    let font = FontId::monospace(14.0);
    let palette = Palette::for_visuals(ui.visuals());
    // `unique` hashes with fixed seeds, so the id is the same every frame.
    let id = Id::unique("script-editor-text");
    let completion_key = ui.input_mut(|i| i.consume_key(Modifiers::COMMAND, Key::Space));
    if ui.input(|i| i.key_pressed(Key::Escape)) {
        state.completions.clear();
    }

    let mut text = state.buffer.text().to_string();
    if let Some(sel) = state.take_caret() {
        set_caret(ui.ctx(), id, &text, sel.start, sel.end);
        ui.memory_mut(|m| m.request_focus(id));
    }

    let line_count = state.buffer.line_count();
    let digits = line_count.to_string().len();
    let numbers: String = (1..=line_count)
        .map(|n| format!("{n:>digits$}"))
        .collect::<Vec<_>>()
        .join("\n");
    let weak = ui.visuals().weak_text_color();

    // The border belongs to the viewport, not to the text widget: long lines scroll sideways
    // inside it and all four edges stay.
    let theme = style::theme(ui.ctx());
    let frame = egui::Frame::NONE
        .fill(theme.bg0)
        .stroke(egui::Stroke::new(1.0, theme.line_strong))
        .corner_radius(egui::CornerRadius::same(style::RADIUS))
        .inner_margin(egui::Margin::same(style::SPACE_1 as i8));
    let border = frame.total_margin().sum().y;
    let height = (ui.available_height() - border).max(240.0);
    // The row height the code view draws with (the numbers and the text share the font), and the
    // line a step asked to bring into sight: a third of the way down, so its context shows.
    let row = ui.ctx().fonts_mut(|f| f.row_height(&font)).max(1.0);
    let scroll = state
        .scroll_to
        .take()
        .map(|line| ((line.saturating_sub(1)) as f32 * row - height / 3.0).max(0.0));
    frame.show(ui, |ui| {
        let mut area = ScrollArea::both()
            .id_salt("script_scroll")
            .auto_shrink([false, false])
            .max_height(height);
        if let Some(offset) = scroll {
            area = area.vertical_scroll_offset(offset);
        }
        let shown = area.show(ui, |ui| {
            ui.horizontal_top(|ui| {
                // The text widget starts its first line below its inner margin, so the
                // numbers start there too.
                let top = ui.spacing().button_padding.y;
                egui::Frame::NONE
                    .inner_margin(egui::Margin {
                        top: top as i8,
                        ..egui::Margin::ZERO
                    })
                    .show(ui, |ui| {
                        ui.add(
                            egui::Label::new(RichText::new(numbers).font(font.clone()).color(weak))
                                .extend(),
                        );
                    });
                let mut layouter = |ui: &Ui, buf: &dyn egui::TextBuffer, _wrap: f32| {
                    let job = layout_job(buf.as_str(), &palette, &font, f32::INFINITY);
                    ui.painter().layout_job(job)
                };
                // As wide as its longest line (at least the room left), so the scroll area
                // can reach the end of every line.
                let longest = layouter(ui, &text, f32::INFINITY).size().x
                    + 4.0 * ui.spacing().button_padding.x;
                let width = longest.max(ui.available_width());
                // A game script stays selectable and copyable: the widget is interactive,
                // and its change goes through `apply_typed`, which makes the mod's copy
                // first.
                let out = TextEdit::multiline(&mut text)
                    .id(id)
                    .code_editor()
                    .frame(egui::Frame::NONE.inner_margin(ui.spacing().button_padding))
                    .min_size(egui::vec2(width, 0.0))
                    .desired_width(width)
                    .desired_rows(24)
                    .layouter(&mut layouter)
                    .show(ui);
                if let Some(range) = out.cursor_range {
                    let char_index: usize = range.primary.index.into();
                    state.cursor = char_to_byte(&text, char_index);
                }
                if out.response.changed() {
                    state.apply_typed(text.clone());
                }
            });
            // Room below the last line, so "go to the last line" can put it a third down the view
            // instead of being clamped to a bottom where the last row only just fits (the same
            // scroll-past-the-end every text view gives: `script.reveals` then has an exact band).
            ui.add_space(height * 0.5);
        });
        // What the code view just showed: the probe `script.first_line`/`script.reveals` reads it
        // (the scroll area's own viewport and content, not the height asked for).
        state.code_view = Some(CodeView {
            offset: shown.state.clamped_offset().y,
            height: shown.inner_rect.height(),
            row,
            content: shown.content_size.y,
            lines: state.buffer.line_count(),
        });
    });

    if completion_key && !state.readonly {
        state.complete_at_caret();
    }
    completion_list(ui, state);
}

/// The right pane: what the open script is and which side of an override it is on.
fn inspector_pane(ui: &mut Ui, state: &mut ScriptEditState) {
    widgets::pane(
        ui,
        PaneSide::Inspector,
        Some(Icon::Info),
        "This script",
        None,
        |ui| {
            let no_script = state.buffer.path().is_none() && state.buffer.text().is_empty();
            if no_script {
                ui.label(
                    RichText::new("Open a script to see where it lives, whether it overrides a game script, and what it contains.")
                        .small()
                        .color(EMBER_FORGE.mute),
                );
                return;
            }
            let file = state.buffer.file_name();
            let origin = if state.readonly {
                "The game (read-only)"
            } else {
                "Your mod"
            };
            let (override_state, meaning) = if state.readonly {
                (
                    "none yet",
                    "Type in the script: the first change makes your mod's copy and lands there",
                )
            } else if state.files.iter().any(|row| {
                row.origin == Origin::Mod
                    && row.overrides
                    && state.buffer.path() == Some(row.path.as_path())
            }) {
                (
                    "replaces the game's script",
                    "The game runs your copy instead of its own file of the same path",
                )
            } else {
                ("your own script", "The game runs it from your mod")
            };
            let rows: [(&str, String, &str); 6] = [
                ("File", file.clone(), "The file's name"),
                ("In", origin.to_string(), "Which folder the open copy comes from"),
                ("Override", override_state.to_string(), meaning),
                (
                    "Lines",
                    state.buffer.line_count().to_string(),
                    "How many lines the script has",
                ),
                (
                    "Encoding",
                    state.buffer.encoding().label().to_string(),
                    "How the file's bytes are read and written (the game's scripts are Windows-1252)",
                ),
                (
                    "Saved",
                    if state.buffer.is_dirty() { "unsaved changes" } else { "saved" }.to_string(),
                    "Whether the buffer differs from the file",
                ),
            ];
            for (label, value, meaning) in rows {
                widgets::property_wrapped(ui, label, &value, meaning);
            }
            ui.add_space(style::SPACE_2);
            ui.separator();
            if state.readonly {
                ui.label(
                    RichText::new(
                        "This is the game's script. Type in the code view and the editor makes \
                         your mod's own copy first, then applies the change to it. Save writes \
                         the copy; the game then runs it instead of the original.",
                    )
                    .small()
                    .color(EMBER_FORGE.warn),
                );
            } else if state.problems.is_empty() {
                ui.label(
                    RichText::new("The syntax check found nothing to fix.")
                        .small()
                        .color(EMBER_FORGE.ok),
                );
            } else {
                ui.label(
                    RichText::new(format!(
                        "{} syntax problem{} are in the Problems dock, with their lines.",
                        state.problems.len(),
                        crate::ui::widgets::plural_suffix(state.problems.len())
                    ))
                    .small()
                    .color(EMBER_FORGE.error),
                );
            }
            if let Some(path) = state.buffer.path() {
                ui.add_space(style::SPACE_2);
                // The mod's copy lies under this checkout's run folder: drawn relative, the line
                // is the same words in every worktree (crate::ui::paths::display).
                ui.label(
                    RichText::new(crate::ui::paths::display(path))
                        .small()
                        .monospace()
                        .color(EMBER_FORGE.mute),
                );
            }
        },
    );
}

fn completion_list(ui: &mut Ui, state: &mut ScriptEditState) {
    if state.completions.is_empty() {
        return;
    }
    let items = state.completions.clone();
    let mut chosen = None;
    let theme = style::theme(ui.ctx());
    egui::Frame::NONE
        .fill(theme.bg2)
        .stroke(egui::Stroke::new(1.0, theme.line))
        .corner_radius(egui::CornerRadius::same(style::RADIUS_LARGE))
        .inner_margin(egui::Margin::same(style::SPACE_2 as i8))
        .show(ui, |ui| {
            ui.label(
                RichText::new("Ctrl+Space lists the script API; click to insert, Esc closes")
                    .small()
                    .color(theme.mute),
            );
            for entry in &items {
                let label = format!("{}   {}", entry.qualified(), entry.doc);
                let row = ListRow {
                    tooltip: Some(entry.doc.as_str()),
                    ..ListRow::new(&label)
                };
                let id = egui::Id::unique(("script_completion", entry.name));
                if widgets::list_row(ui, id, row).clicked() {
                    chosen = Some(entry.name);
                }
            }
        });
    if let Some(name) = chosen {
        state.insert_completion(name);
    }
}

/// Select `from..to` (byte offsets) in the text widget `id`, and ask for focus.
fn set_caret(ctx: &egui::Context, id: Id, text: &str, from: usize, to: usize) {
    let mut st = TextEditState::load(ctx, id).unwrap_or_default();
    let a = byte_to_char(text, from);
    let b = byte_to_char(text, to);
    st.cursor
        .set_char_range(Some(CCursorRange::two(CCursor::new(a), CCursor::new(b))));
    st.store(ctx, id);
}

/// The character index of a byte offset, moving back to a character boundary if needed.
pub fn byte_to_char(text: &str, byte: usize) -> usize {
    let mut end = byte.min(text.len());
    while !text.is_char_boundary(end) {
        end -= 1;
    }
    text.get(..end).map_or(0, |s| s.chars().count())
}

/// The byte offset of a character index; past the end, the text's length.
pub fn char_to_byte(text: &str, index: usize) -> usize {
    text.char_indices()
        .nth(index)
        .map_or(text.len(), |(b, _)| b)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A fresh folder under the temp dir, named for the test.
    fn scratch(tag: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("oc-script-view-{tag}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn char_and_byte_positions_agree() {
        let text = "aé€b";
        assert_eq!(byte_to_char(text, 0), 0);
        assert_eq!(byte_to_char(text, 1), 1);
        assert_eq!(byte_to_char(text, 3), 2);
        assert_eq!(byte_to_char(text, 6), 3);
        // Inside a character moves back to its start.
        assert_eq!(byte_to_char(text, 2), 1);
        // Past the end clamps.
        assert_eq!(byte_to_char(text, 99), 4);
        assert_eq!(char_to_byte(text, 2), 3);
        assert_eq!(char_to_byte(text, 4), text.len());
        assert_eq!(char_to_byte(text, 99), text.len());
        for i in 0..=4 {
            assert_eq!(byte_to_char(text, char_to_byte(text, i)), i);
        }
    }

    #[test]
    fn completion_insert_replaces_the_word_before_the_caret() {
        let mut s = ScriptEditState::new(Vec::new());
        s.buffer = Buffer::from_text(None, "local v = Ge".to_string());
        s.cursor = s.buffer.text().len();
        s.insert_completion("GetHealth");
        assert_eq!(s.buffer.text(), "local v = GetHealth");
        assert_eq!(s.place_cursor, Some("local v = GetHealth".len()));
    }

    #[test]
    fn go_to_line_places_the_caret_at_the_line_start() {
        let mut s = ScriptEditState::new(Vec::new());
        s.buffer = Buffer::from_text(None, "a\nbb\nccc".to_string());
        assert!(s.go_to_line(2));
        assert_eq!(s.take_caret(), Some(2..2));
        assert_eq!(s.scroll_to, Some(2), "the view scrolls the line into sight");
        assert!(!s.go_to_line(9));
    }

    #[test]
    fn a_goto_step_scrolls_the_code_view_to_the_line_it_names() {
        let mut s = ScriptEditState::new(Vec::new());
        s.buffer = Buffer::from_text(None, "a\nb\nc\n".to_string());
        // The scenario runner's step: the Go-to-line box's rule, so a typed line at the end of a
        // long script is on screen in the capture.
        assert_eq!(s.apply_step("goto=end"), Ok(()));
        assert_eq!(s.scroll_to, Some(4));
        assert_eq!(s.take_caret(), Some(6..6));
        assert_eq!(
            s.cursor_line(),
            1,
            "the caret is only placed, not moved yet"
        );
        s.cursor = 6;
        assert_eq!(s.cursor_line(), 4);
        assert!(s.apply_step("goto=2").is_ok());
        assert_eq!(s.scroll_to, Some(2));
        assert!(s.apply_step("goto=nine").is_err());
    }

    #[test]
    fn the_code_view_reports_the_lines_it_shows() {
        // The bottom of a 92-line script in a 22-row view: line 92 is on screen, line 70 is not.
        let bottom = CodeView {
            offset: 70.0 * 17.0,
            height: 22.0 * 17.0,
            row: 17.0,
            content: 92.0 * 17.0,
            lines: 92,
        };
        assert_eq!(bottom.visible(), (71, 92));
        assert!(bottom.shows(92), "the typed line at the end is visible");
        assert!(!bottom.shows(70));
        // The top of the same script.
        let top = CodeView {
            offset: 0.0,
            ..bottom
        };
        assert_eq!(top.visible(), (1, 22));
        assert!(!top.shows(92));
        // No draw yet is no answer, never a claim of "visible".
        let empty = CodeView {
            offset: 0.0,
            height: 0.0,
            row: 17.0,
            content: 0.0,
            lines: 0,
        };
        assert_eq!(empty.visible(), (0, 0));
        assert!(!empty.shows(1));
    }

    #[test]
    fn a_dirty_script_is_not_replaced_by_open() {
        let mut s = ScriptEditState::new(Vec::new());
        s.buffer.set_text("changed".to_string());
        assert!(!s.open(Path::new("does-not-matter.lua")));
        assert!(s.buffer.is_dirty());
    }

    /// EDAUD-05: a second script asked for while the buffer has unsaved changes does not refuse
    /// any more - the request waits for the shell's save-first question, and `open_now` (the
    /// answer's carry-out) opens it. The programmatic `open` keeps its refusal.
    #[test]
    fn a_second_script_asked_for_while_dirty_waits_for_the_guard() {
        let dir =
            std::env::temp_dir().join(format!("editor-script-open-guard-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let a = dir.join("a.lua");
        let b = dir.join("b.lua");
        std::fs::write(&a, "x = 1\n").unwrap();
        std::fs::write(&b, "y = 2\n").unwrap();
        let mut s = ScriptEditState::new(Vec::new());
        assert!(s.open(&a));
        s.apply_change(s.buffer.text().replace("x = 1", "x = 2"), "typed");
        assert!(s.buffer.is_dirty(), "the edit is unsaved");
        s.open_requested(&b);
        assert_eq!(s.take_pending_open().as_deref(), Some(b.as_path()));
        assert!(
            s.buffer.path() == Some(a.as_path()),
            "the open script is unchanged until the guard answers"
        );
        assert!(s.take_pending_open().is_none(), "the request is taken once");
        // The same request through the programmatic `open` is still refused.
        assert!(!s.open(&b));
        assert!(s.buffer.path() == Some(a.as_path()));
        // The guard's discard answers: open_now switches, and the new buffer is clean.
        s.open_now(&b);
        assert_eq!(s.buffer.path(), Some(b.as_path()));
        assert!(!s.buffer.is_dirty());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn the_list_is_bound_to_a_mod_and_an_install() {
        let dir = scratch("bind");
        let mod_dir = dir.join("mod");
        let install = dir.join("install");
        std::fs::create_dir_all(mod_dir.join("script")).unwrap();
        std::fs::create_dir_all(install.join("script")).unwrap();
        std::fs::write(mod_dir.join("script").join("mine.lua"), "x").unwrap();
        std::fs::write(install.join("script").join("base.lua"), "y").unwrap();
        let mut s = ScriptEditState::new(Vec::new());
        s.set_sources(Some(&mod_dir), Some(&install));
        let shape: Vec<(String, Origin)> = s
            .files
            .iter()
            .map(|f| (f.label.clone(), f.origin))
            .collect();
        assert_eq!(
            shape,
            vec![
                ("mine.lua".to_string(), Origin::Mod),
                ("base.lua".to_string(), Origin::Base),
            ]
        );
        // The tree holds the same two rows, the mod's first.
        let tree = s.tree();
        assert_eq!(
            tree.iter()
                .map(|section| section.origin)
                .collect::<Vec<_>>(),
            [Origin::Mod, Origin::Base]
        );
        // An install script opens read-only: saving is refused and the text is untouched.
        assert!(s.open(&install.join("script").join("base.lua")));
        assert!(s.readonly);
        s.save();
        assert!(s.status.contains("read-only"));
        assert_eq!(
            std::fs::read_to_string(install.join("script").join("base.lua")).unwrap(),
            "y"
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_file_under_the_install_opens_read_only_wherever_it_sits() {
        let dir = scratch("install-file");
        let mod_dir = dir.join("mod");
        let install = dir.join("install");
        let loose_dir = install.join("modding").join("Original Scripts");
        std::fs::create_dir_all(mod_dir.join("script")).unwrap();
        std::fs::create_dir_all(&loose_dir).unwrap();
        let loose = loose_dir.join("Notes.lua");
        std::fs::write(&loose, "print('loose')\n").unwrap();
        let mut s = ScriptEditState::new(Vec::new());
        s.set_sources(Some(&mod_dir), Some(&install));

        // Outside every script folder, but under the install: read-only, and not saved over.
        assert!(s.open(&loose));
        assert!(s.readonly);
        s.save();
        assert!(s.status.contains("read-only"));
        assert_eq!(std::fs::read_to_string(&loose).unwrap(), "print('loose')\n");

        // A file from the mod, outside the script folder, stays editable.
        let mod_file = mod_dir.join("notes.lua");
        std::fs::write(&mod_file, "print('mod')\n").unwrap();
        assert!(s.open(&mod_file));
        assert!(!s.readonly);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_script_from_the_official_text_opens_read_only_and_overrides_in_the_mod() {
        let dir = scratch("official-open");
        let mod_dir = dir.join("mod");
        let install = dir.join("install");
        let official = install
            .join("modding")
            .join("Original Scripts")
            .join("script");
        std::fs::create_dir_all(&mod_dir).unwrap();
        std::fs::create_dir_all(official.join("gds")).unwrap();
        let file = official.join("gds").join("Quest.lua");
        std::fs::write(&file, "print('official')\n").unwrap();
        let mut s = ScriptEditState::new(Vec::new());
        s.set_sources(Some(&mod_dir), Some(&install));

        assert!(s.open(&file));
        assert!(s.readonly);
        assert!(s.status.contains("read-only"));
        s.save();
        assert_eq!(
            std::fs::read_to_string(&file).unwrap(),
            "print('official')\n"
        );

        assert!(s.override_open_script());
        assert!(!s.readonly);
        let copy = mod_dir.join("script").join("gds").join("Quest.lua");
        assert_eq!(s.buffer.path(), Some(copy.as_path()));
        assert_eq!(
            std::fs::read_to_string(&copy).unwrap(),
            "print('official')\n"
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn typing_in_a_game_script_makes_one_override_and_one_history_step() {
        let dir = scratch("type-override");
        let mod_dir = dir.join("mod");
        let base_script = dir.join("install").join("script");
        std::fs::create_dir_all(&mod_dir).unwrap();
        std::fs::create_dir_all(base_script.join("gds")).unwrap();
        let base = base_script.join("gds").join("Quest.lua");
        std::fs::write(&base, "x = 1\n").unwrap();
        let mut s = ScriptEditState::new(Vec::new());
        s.set_sources(Some(&mod_dir), Some(&dir.join("install")));
        assert!(s.open(&base));
        assert!(s.readonly);

        // The first typed character makes the mod's copy of the same path and lands on it.
        assert!(s.apply_typed("x = 2\n".to_string()));
        assert!(!s.readonly);
        let copy = mod_dir.join("script").join("gds").join("Quest.lua");
        assert_eq!(s.buffer.path(), Some(copy.as_path()));
        assert_eq!(s.buffer.text(), "x = 2\n");
        assert!(s.buffer.is_dirty());
        // One undo entry, so the History hook noted one step, naming the copy.
        let steps = s.take_steps();
        assert_eq!(steps.len(), 1, "one edit is one step");
        assert_eq!(steps[0].owner(), Owner::Scripts);
        assert!(steps[0].name().contains("Quest.lua"), "{}", steps[0].name());
        // The tree shows both sides of the override at once, before Save.
        let tree = s.tree();
        assert!(tree.first().is_some_and(|section| section
            .folders
            .iter()
            .any(|folder| folder.files.iter().any(|file| file.overrides))));
        assert!(tree.get(1).is_some_and(|section| section
            .folders
            .iter()
            .any(|folder| folder.files.iter().any(|file| file.shadowed))));
        // One Ctrl+Z (routed here by the project History) takes the change back, leaving the
        // mod's copy holding the game's text; the step was not noted twice.
        assert!(s.undo());
        assert_eq!(s.buffer.text(), "x = 1\n");
        assert!(s.take_steps().is_empty(), "undo notes nothing");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn typing_in_an_already_overridden_game_script_opens_the_copy_and_keeps_it() {
        // The typed text comes from the game's file; writing it over the mod's copy would lose
        // changes the user never saw, so the copy is opened and the keystroke is dropped.
        let dir = scratch("overridden-type");
        let mod_dir = dir.join("mod");
        let base_script = dir.join("install").join("script");
        std::fs::create_dir_all(mod_dir.join("script").join("gds")).unwrap();
        std::fs::create_dir_all(base_script.join("gds")).unwrap();
        let base = base_script.join("gds").join("Quest.lua");
        std::fs::write(&base, "x = 1\n").unwrap();
        let copy = mod_dir.join("script").join("gds").join("Quest.lua");
        std::fs::write(&copy, "x = 10\n").unwrap();
        let mut s = ScriptEditState::new(Vec::new());
        s.set_sources(Some(&mod_dir), Some(&dir.join("install")));
        assert!(s.open(&base));
        assert!(s.readonly);
        assert!(!s.apply_typed("x = 2\n".to_string()), "the key is dropped");
        assert_eq!(s.buffer.path(), Some(copy.as_path()));
        assert_eq!(s.buffer.text(), "x = 10\n", "the copy is untouched");
        assert!(!s.buffer.is_dirty());
        assert!(s.status.contains("already overrides"), "{}", s.status);
        assert!(s.take_steps().is_empty(), "no step for a dropped key");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn the_tree_marks_both_sides_of_an_override() {
        // The mod's row says "override" (an accent pill) and the game's says "overridden" (a blue
        // pill): both are drawn by the real section, inside their row's width.
        let dir = scratch("tree-badges");
        let mod_dir = dir.join("mod");
        let install = dir.join("install");
        std::fs::create_dir_all(mod_dir.join("script").join("gds")).unwrap();
        std::fs::create_dir_all(install.join("script").join("gds")).unwrap();
        std::fs::write(
            mod_dir.join("script").join("gds").join("Quest.lua"),
            "x = 1\n",
        )
        .unwrap();
        std::fs::write(
            install.join("script").join("gds").join("Quest.lua"),
            "x = 1\n",
        )
        .unwrap();
        let mut s = ScriptEditState::new(Vec::new());
        s.set_sources(Some(&mod_dir), Some(&install));
        let ctx = egui::Context::default();
        let input = egui::RawInput {
            screen_rect: Some(egui::Rect::from_min_size(
                egui::Pos2::ZERO,
                egui::vec2(1600.0, 900.0),
            )),
            ..egui::RawInput::default()
        };
        let mut output = ctx.run_pass(input, |ctx| {
            style::apply(ctx);
            ctx.root_ui(|ui| {
                show(ui, &mut s, &crate::catalog::Catalog::default());
            });
        });
        let pills = |fill: egui::Color32| -> Vec<egui::Rect> {
            output
                .shapes
                .iter()
                .filter_map(|clipped| match &clipped.shape {
                    egui::Shape::Rect(rect) if rect.fill == fill => Some(rect.rect),
                    _ => None,
                })
                .filter(|rect| rect.width() > 40.0)
                .collect()
        };
        assert!(
            !pills(EMBER_FORGE.accent_bg).is_empty(),
            "the mod's override badge is drawn"
        );
        assert!(
            !pills(EMBER_FORGE.blue_bg).is_empty(),
            "the game's overridden badge is drawn"
        );
        output.textures_delta.clear();
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn an_official_script_opened_before_the_sources_are_bound_turns_read_only() {
        let dir = scratch("official-order");
        let mod_dir = dir.join("mod");
        let install = dir.join("install");
        let official = install
            .join("modding")
            .join("Original Scripts")
            .join("script");
        std::fs::create_dir_all(&mod_dir).unwrap();
        std::fs::create_dir_all(&official).unwrap();
        let file = official.join("AiHelper.lua");
        std::fs::write(&file, "x = 1\n").unwrap();
        let mut s = ScriptEditState::new(Vec::new());
        // Opened with no sources bound: not in any known root, so it is editable for now.
        assert!(s.open(&file));
        assert!(!s.readonly);
        // Binding the sources judges the open script again.
        s.set_sources(Some(&mod_dir), Some(&install));
        assert!(s.readonly);
        s.save();
        assert!(s.status.contains("read-only"));
        assert_eq!(std::fs::read_to_string(&file).unwrap(), "x = 1\n");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn overriding_an_install_script_opens_the_editable_mod_copy_and_saves_there() {
        let dir = scratch("override");
        let mod_dir = dir.join("mod");
        let install = dir.join("install");
        std::fs::create_dir_all(&mod_dir).unwrap();
        std::fs::create_dir_all(install.join("script")).unwrap();
        let base = install.join("script").join("Patch.lua");
        std::fs::write(&base, "print('base')\n").unwrap();
        let mut s = ScriptEditState::new(Vec::new());
        s.set_sources(Some(&mod_dir), Some(&install));
        assert!(s.open(&base));
        assert!(s.override_open_script());
        assert!(!s.readonly);
        let copy = mod_dir.join("script").join("Patch.lua");
        assert_eq!(s.buffer.path(), Some(copy.as_path()));
        assert!(s
            .files
            .iter()
            .any(|f| f.path == copy && f.origin == Origin::Mod && f.overrides));
        assert!(s.files.iter().any(|f| f.path == base && f.shadowed));

        assert!(s.apply_typed("print('mine')\n".to_string()));
        s.save();
        assert_eq!(std::fs::read_to_string(&copy).unwrap(), "print('mine')\n");
        assert_eq!(std::fs::read_to_string(&base).unwrap(), "print('base')\n");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn save_writes_the_script_once() {
        // Inside a project the bytes wait for the project Save (UX-07); a save with nothing
        // changed writes nothing, so one Save puts the file on disk once.
        let dir = scratch("save-once");
        let mod_dir = dir.join("mod");
        let script = mod_dir.join("script").join("p1").join("n1.lua");
        std::fs::create_dir_all(script.parent().unwrap()).unwrap();
        crate::staged::set_root(Some(mod_dir));
        let mut s = ScriptEditState::new(Vec::new());
        std::fs::write(&script, "").unwrap();
        assert!(s.open(&script));
        assert!(
            !s.waits_for_save(),
            "a mod script with nothing typed has nothing to save"
        );
        assert!(s.apply_typed("x = 1\n".to_string()));
        assert!(s.waits_for_save());
        s.save();
        assert!(!s.buffer.is_dirty(), "the save marked it clean");
        assert!(s.waits_for_save(), "held, not yet on disk");
        assert_eq!(
            crate::staged::pending_count(),
            1,
            "one file, one write waiting"
        );
        // A second Save writes nothing: the buffer has no change.
        s.save();
        assert_eq!(crate::staged::pending_count(), 1, "still one write waiting");
        assert_eq!(
            crate::staged::flush().unwrap(),
            1,
            "the project Save writes it once"
        );
        assert_eq!(std::fs::read_to_string(&script).unwrap(), "x = 1\n");
        assert_eq!(crate::staged::pending_count(), 0);
        assert!(!s.waits_for_save());
        s.written_by_project_save();
        assert_eq!(s.status, "Saved n1.lua with the project");
        crate::staged::set_root(None);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_block_edit_reaches_the_buffer_and_undoes_there() {
        let mut s = ScriptEditState::new(Vec::new());
        s.buffer = Buffer::from_text(None, "function f()\n    A{}\nend\n".to_string());
        s.blocks.sync(s.buffer.text());
        // Add a call to the function's body, as the block view's palette does.
        {
            let tree = s.blocks.tree_mut();
            let mut block = None;
            if let Some(item) = tree.body.items.first_mut() {
                if let crate::script::blocks::model::Kind::Function(f) = &mut item.block.kind {
                    let lead = f.body.lead_for_new("    ");
                    block = Some((f, lead));
                }
            }
            let Some((f, lead)) = block else {
                return;
            };
            f.body.items.push(crate::script::blocks::model::Item::new(
                lead,
                crate::script::blocks::model::Block::new(crate::script::blocks::model::Kind::Call(
                    crate::script::blocks::model::Call::empty("Stop"),
                )),
            ));
            tree.body.items[0].block.forget_raw();
        }
        assert!(s.commit_block_edits());
        assert!(s.buffer.text().contains("Stop()"), "{}", s.buffer.text());
        assert!(s.buffer.is_dirty());
        // The syntax check accepts what the block view wrote.
        s.refresh_problems();
        assert!(s.problems.is_empty(), "{:?}", s.problems);
        // One Ctrl+Z takes the block edit back, and the block view re-parses the old text.
        assert!(s.undo());
        assert_eq!(s.buffer.text(), "function f()\n    A{}\nend\n");
        s.blocks.sync(s.buffer.text());
        assert_eq!(s.blocks.tree().census().calls, 1);
        // One edit, one step.
        assert_eq!(s.take_steps().len(), 1);
        assert!(s.take_steps().is_empty(), "undo notes nothing");
    }

    #[test]
    fn the_section_draws_its_three_panes_in_both_views() {
        // The tree, the editor and the inspector all draw, with and without a script, in both
        // views; the section reports no action without a click.
        let ctx = egui::Context::default();
        let mut s = ScriptEditState::new(Vec::new());
        for (text, mode, path) in [
            ("", Mode::Blocks, None),
            ("A{ B = 1 }\n", Mode::Blocks, Some("p1/n1.lua")),
            ("A{ B = 1 }\n", Mode::Code, Some("p1/n1.lua")),
            ("x = = 1\n", Mode::Code, None),
        ] {
            s.buffer = Buffer::from_text(path.map(PathBuf::from), text.to_string());
            s.mode = mode;
            let mut drawn = false;
            let mut actions = None;
            let mut output = ctx.run_pass(egui::RawInput::default(), |ctx| {
                ctx.root_ui(|ui| {
                    actions = Some(show(ui, &mut s, &crate::catalog::Catalog::default()));
                    drawn = true;
                });
            });
            assert!(drawn, "the section ran");
            assert!(!output.shapes.is_empty(), "the section painted nothing");
            assert_eq!(actions, Some(Actions::default()), "no click, no action");
            output.textures_delta.clear();
        }
    }

    #[test]
    fn the_idle_check_waits_for_stillness_then_runs_once() {
        let mut s = ScriptEditState::new(Vec::new());
        s.buffer = Buffer::from_text(None, "x = = 1".to_string());
        let t0 = Instant::now();
        // Nothing pending: nothing to wait for.
        assert!(s.tick_idle(t0).is_none());
        assert!(s.problems.is_empty());
        s.mark_edited();
        let start = s.edited_at.unwrap_or(t0);
        // Still typing: wait the rest of the window.
        let early = start + Duration::from_millis(200);
        let wait = s.tick_idle(early);
        assert_eq!(wait, Some(IDLE_CHECK - Duration::from_millis(200)));
        assert!(s.problems.is_empty());
        // Idle long enough: the check runs and reports the syntax error.
        assert!(s.tick_idle(start + IDLE_CHECK).is_none());
        assert_eq!(s.problems.len(), 1);
        assert!(s.tick_idle(start + IDLE_CHECK * 3).is_none());
    }

    #[test]
    fn shortcuts_report_undo_and_redo_and_name_their_fields() {
        let mut s = ScriptEditState::new(Vec::new());
        s.buffer = Buffer::from_text(None, "one".to_string());
        // A large edit is its own undo step; the shortcut is the shell's to route.
        s.buffer.set_text("one two three".to_string());
        let (actions, focus) = s.run_shortcut(Shortcut::Undo);
        assert!(actions.undo && !actions.redo && !actions.save);
        assert_eq!(focus, None);
        let (actions, focus) = s.run_shortcut(Shortcut::Find);
        assert_eq!(actions, Actions::default());
        assert!(s.find_open);
        assert_eq!(focus, Some(Focus::Find));
        let (actions, focus) = s.run_shortcut(Shortcut::GoTo);
        assert_eq!(actions, Actions::default());
        assert_eq!(focus, Some(Focus::GoTo));

        // The buffer's own undo still takes the step when the shell routes it here.
        assert!(s.undo());
        assert_eq!(s.buffer.text(), "one");
        assert!(s.redo());
        assert_eq!(s.buffer.text(), "one two three");
        // Undo on a game script does nothing.
        s.readonly = true;
        let before = s.buffer.text().to_string();
        assert!(!s.undo());
        assert_eq!(s.buffer.text(), before);
    }

    #[test]
    fn the_steps_name_the_buffer_they_belong_to_and_are_kept_for_the_shell() {
        let mut s = ScriptEditState::new(Vec::new());
        s.buffer = Buffer::from_text(Some(PathBuf::from("p1/n1.lua")), String::new());
        assert!(s.apply_typed("x".to_string()));
        assert!(s.apply_typed("x =".to_string()));
        assert_eq!(s.take_steps().len(), 1, "one typing run is one step");
        assert!(s.take_steps().is_empty(), "a drain happens once");
        // Opening a script starts a new serial, so the shell forgets the earlier buffer's steps.
        let dir = scratch("serial");
        let file = dir.join("n2.lua");
        std::fs::write(&file, "y = 1\n").unwrap();
        let mut fresh = ScriptEditState::new(Vec::new());
        let before = fresh.load_serial();
        assert!(fresh.open(&file));
        assert!(fresh.load_serial() > before);
        assert!(fresh.take_steps().is_empty());
        let _ = std::fs::remove_dir_all(&dir);
    }
}
