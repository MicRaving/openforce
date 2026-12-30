// SPDX-License-Identifier: GPL-3.0-or-later
//! The block view: the script drawn as nested frames, with a right bar of blocks, patterns
//! and the script's variables.
//!
//! The tree is kept beside the buffer text it was parsed from ([`BlockView::sync`] re-parses only
//! when the text changed, so undo in the code view, a save and an override all show up here). An
//! edit changes the tree only; [`BlockView::show`] reports it and the caller writes
//! [`BlockView::print`] back into the same [`crate::script::buffer::Buffer`] the code
//! view uses, so undo is one history for both views.
//!
//! The right bar lists the patterns, the game's calls by intent ("Quests", "Dialog", ...) and
//! by family, and the script's variables; a double-click or click inserts a ready block with
//! defaults. Fields draw by kind: a checkbox for yes/no, a dropdown for choices, a catalogue
//! picker for ids, and a text field marked *advanced* when nothing is known.
//!
//! Read-only scripts (an install script that was not overridden) draw the same frames with every
//! edit disabled.

use super::model::{
    Args, Assign, Block, Body, Call, Census, Expr, Field, Item, Kind, Signature, Tree,
};
use super::schema::{self, CallSchema, Param, ParamKind};
use crate::catalog::Catalog;
use crate::script::api::{ApiEntry, ApiIndex};
use crate::script::highlight;
use crate::ui::icons::Icon;
use crate::ui::style;
use crate::ui::widgets::{self, ButtonKind, ComboWidth, PaneSide};
use egui::{FontId, RichText, ScrollArea, TextEdit, Ui};

/// How deep the view draws nested values before it stops opening frames.
const MAX_NESTING: usize = 12;
/// How many of the script's own calls the palette lists.
const PALETTE_CALLS: usize = 60;
/// How many statements one body draws. A script with thousands of calls (a SQL data file) would
/// otherwise build a frame per statement every frame; the rest is counted, not drawn.
const MAX_ITEMS_PER_BODY: usize = 200;
/// How many rows a catalogue picker lists at once.
const PICKER_LIMIT: usize = 40;

/// Which view the script pane shows (`docs/EDITOR-PLAN.md` M-E7).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum Mode {
    /// The text editor (M-E2).
    #[default]
    Code,
    /// The block tree (M-E7).
    Blocks,
}

/// What a frame's buttons asked for.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Action {
    None,
    Up,
    Down,
    Duplicate,
    Remove,
}

/// The block view's state: the tree, the text it came from, the bar's fields, and what the
/// script declares.
#[derive(Debug, Default)]
pub struct BlockView {
    tree: Tree,
    /// The buffer text the tree was parsed from.
    source: String,
    /// The tree's census and call signatures, refreshed when the tree changes: a script with
    /// thousands of statements must not be walked again every frame.
    census: Census,
    sigs: Vec<Signature>,
    /// The variables the script declares, refreshed with the tree facts.
    variables: Vec<VariableDecl>,
    /// The palette's filter text (the per-body "+ block" menu).
    pub filter: String,
    /// The right bar's search text.
    pub bar_search: String,
    /// The text typed into the open catalogue picker, kept so it survives the frame.
    picker_search: String,
    /// The field whose catalogue picker is open: the call target, the field key and the value's
    /// index, joined with dots.
    open_picker: Option<String>,
    /// The variable being renamed, while the rename field is open.
    renaming: Option<String>,
    /// Scroll the tree to its end for the next few frames (a scripted insert added something
    /// there; the first frame's layout does not know the new height yet).
    scroll_to_end: u8,
    /// The last thing worth telling the user (an edit, a refusal).
    pub notice: String,
    /// An edit reached the tree this frame.
    edited: bool,
}

/// A variable the script declares (`local Gold = 0`, `Found = false`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct VariableDecl {
    pub name: String,
    pub local: bool,
}

impl BlockView {
    pub fn new() -> Self {
        BlockView::default()
    }

    /// Re-parse when the buffer's text is not the one the tree was built from.
    pub fn sync(&mut self, text: &str) {
        if text != self.source {
            self.tree = Tree::parse(text);
            self.source = text.to_string();
            self.notice.clear();
            self.cache_tree_facts();
        }
    }

    /// Take `text` as the text the tree now prints: the caller wrote it into the buffer.
    pub fn adopt(&mut self, text: String) {
        self.source = text;
        self.cache_tree_facts();
    }

    fn cache_tree_facts(&mut self) {
        self.census = self.tree.census();
        self.sigs = self.tree.signatures();
        self.variables = collect_variables(&self.tree);
    }

    /// The variables the script declares, in file order.
    pub fn variables(&self) -> &[VariableDecl] {
        &self.variables
    }

    /// The script the tree prints to.
    pub fn print(&self) -> String {
        self.tree.print()
    }

    /// The tree itself, for an edit made outside the drawn frames (and for the tests).
    pub fn tree_mut(&mut self) -> &mut Tree {
        &mut self.tree
    }

    pub fn tree(&self) -> &Tree {
        &self.tree
    }

    /// Draw the block view. Returns whether an edit changed the tree, in which case the caller
    /// writes [`BlockView::print`] into the buffer.
    pub fn show(&mut self, ui: &mut Ui, editable: bool, api: &ApiIndex, catalog: &Catalog) -> bool {
        self.edited = false;
        let census = self.census;
        ui.horizontal_wrapped(|ui| {
            ui.label(RichText::new(summary(&census)).small());
            if !census.is_all_blocks() {
                ui.label(
                    RichText::new(format!(
                        "{} statement{} are outside the subset: they stay as the code they are",
                        census.code,
                        crate::ui::widgets::plural_suffix(census.code)
                    ))
                    .small()
                    .weak(),
                );
            }
            if !editable {
                ui.label(
                    RichText::new("read-only: override the install script in the mod to edit")
                        .small()
                        .italics(),
                );
            }
            if widgets::button(
                ui,
                ButtonKind::Default,
                None,
                "Reparse",
                true,
                "Read the blocks from the script's text again",
            )
            .clicked()
            {
                self.tree = Tree::parse(&self.source);
                self.notice.clear();
                self.cache_tree_facts();
            }
        });
        if !self.notice.is_empty() {
            ui.label(RichText::new(self.notice.as_str()).small());
        }
        // The right bar: patterns, the game's calls by intent and family, the variables. It
        // collects what to insert; the tree takes it once the bar's borrow is done.
        let mut bar = Bar::default();
        egui::Panel::right("script_block_bar")
            .resizable(true)
            .default_size(300.0)
            .frame(egui::Frame::NONE)
            .show(ui, |ui| {
                widgets::pane(
                    ui,
                    PaneSide::Inspector,
                    Some(Icon::Plus),
                    "Blocks",
                    Some("click to insert"),
                    |ui| bar_ui(ui, self, &mut bar, editable, api),
                );
            });
        if let Some(blocks) = bar.insert.take() {
            self.append_blocks(blocks);
        }
        if bar.renamed {
            // A rename rewrote the source text and re-parsed; the caller writes it back.
            self.edited = true;
        }
        let scroll_to_end = std::mem::take(&mut self.scroll_to_end) > 0;
        if self.scroll_to_end > 0 {
            self.scroll_to_end -= 1;
        }
        let edited = {
            let unit = self.tree.unit.clone();
            let mut ctx = Ctx {
                editable,
                unit: &unit,
                sigs: &self.sigs,
                api,
                catalog,
                filter: &mut self.filter,
                notice: &mut self.notice,
                picker_search: &mut self.picker_search,
                open_picker: &mut self.open_picker,
                variables: &self.variables,
                depth: 0,
                edited: false,
            };
            // The tree fills the editor area: the console and the file list are panels cut out of
            // the section already, so every pixel left is the tree's.
            let height = ui.available_height().max(180.0);
            let mut tree_area = ScrollArea::both()
                .id_salt("script_block_tree")
                .auto_shrink([false, false])
                .max_height(height);
            if scroll_to_end {
                // A huge offset clamps to the end, where the scripted insert landed.
                tree_area = tree_area.vertical_scroll_offset(1.0e6);
            }
            tree_area.show(ui, |ui| {
                ui.set_min_width(ui.available_width());
                if body_ui(ui, &mut self.tree.body, &mut ctx) {
                    ctx.edited = true;
                }
            });
            self.edited || ctx.edited
        };
        if edited {
            self.cache_tree_facts();
        }
        edited
    }

    /// A scripted capture inserts a call by name, as the right bar would.
    pub fn insert_named(&mut self, api: &ApiIndex, name: &str) {
        let block = Block::new(Kind::Call(call_for_name(api, name)));
        self.append_blocks(vec![block]);
    }

    /// A scripted capture inserts a pattern of the bar by its plain title.
    pub fn insert_preset(&mut self, title: &str) {
        let Some(preset) = super::presets::all()
            .iter()
            .find(|preset| preset.name.eq_ignore_ascii_case(title))
        else {
            let names: Vec<&str> = super::presets::all().iter().map(|p| p.name).collect();
            self.notice = format!(
                "No pattern called '{title}' (the patterns are: {})",
                names.join(", ")
            );
            return;
        };
        let blocks = preset.blocks();
        self.notice = format!("Inserted the pattern '{}'", preset.name);
        self.append_blocks(blocks);
    }

    /// A scripted capture opens a field's catalogue picker by the field's name (the first
    /// field of that name in the tree).
    pub fn open_picker_on(&mut self, field: &str) {
        self.open_picker = Some(field.trim().to_string());
    }

    /// Append blocks at the end of the script's top level, with the file's own indentation.
    fn append_blocks(&mut self, blocks: Vec<Block>) {
        let indent = self
            .tree
            .body
            .items
            .last()
            .map_or_else(String::new, Item::indent);
        let lead = self.tree.body.lead_for_new(&indent);
        let names: Vec<String> = blocks.iter().map(|block| block.title()).collect();
        for block in blocks {
            self.tree.body.items.push(Item::new(lead.clone(), block));
        }
        let note: Vec<String> = names
            .iter()
            .map(|name| name.chars().take(40).collect())
            .collect();
        self.notice = format!(
            "Added at the end of the script: {} (drag it with up/down)",
            note.join(", ")
        );
        self.edited = true;
    }

    /// Rename a variable everywhere in the script: whole words only, and never inside a string
    /// literal. Returns whether anything changed.
    pub fn rename_variable(&mut self, from: &str, to: &str) -> bool {
        let Some(new_text) = replace_word_outside_strings(&self.source, from, to) else {
            return false;
        };
        if new_text == self.source {
            return false;
        }
        self.tree = Tree::parse(&new_text);
        self.source = new_text;
        self.cache_tree_facts();
        true
    }
}

/// What the frames need that is not the tree: the pickers' sources, the script's variables,
/// and where edits are noted.
struct Ctx<'a> {
    editable: bool,
    unit: &'a str,
    sigs: &'a [Signature],
    api: &'a ApiIndex,
    catalog: &'a Catalog,
    filter: &'a mut String,
    notice: &'a mut String,
    picker_search: &'a mut String,
    /// The field whose catalogue picker is drawn open (a single one at a time).
    open_picker: &'a mut Option<String>,
    variables: &'a [VariableDecl],
    /// The nesting depth: 0 for the top level, one more inside every body.
    depth: usize,
    edited: bool,
}

/// What one frame of the right bar asked for.
#[derive(Default)]
struct Bar {
    /// The blocks to append at the end of the script.
    insert: Option<Vec<Block>>,
    /// A variable rename rewrote the source.
    renamed: bool,
}

impl Ctx<'_> {
    fn indent(&self) -> String {
        self.unit.repeat(self.depth)
    }
}

fn summary(census: &Census) -> String {
    let mut parts: Vec<String> = Vec::new();
    if census.functions > 0 {
        parts.push(format!(
            "{} function{}",
            census.functions,
            crate::ui::widgets::plural_suffix(census.functions)
        ));
    }
    if census.ifs > 0 {
        parts.push(format!(
            "{} if{}",
            census.ifs,
            crate::ui::widgets::plural_suffix(census.ifs)
        ));
    }
    if census.loops > 0 {
        parts.push(format!(
            "{} loop{}",
            census.loops,
            crate::ui::widgets::plural_suffix(census.loops)
        ));
    }
    if census.assigns > 0 {
        parts.push(format!(
            "{} assignment{}",
            census.assigns,
            crate::ui::widgets::plural_suffix(census.assigns)
        ));
    }
    if census.returns > 0 {
        parts.push(format!(
            "{} return{}",
            census.returns,
            crate::ui::widgets::plural_suffix(census.returns)
        ));
    }
    if census.calls > 0 {
        parts.push(format!(
            "{} call{}",
            census.calls,
            crate::ui::widgets::plural_suffix(census.calls)
        ));
    }
    if census.code > 0 {
        parts.push(format!(
            "{} code block{}",
            census.code,
            crate::ui::widgets::plural_suffix(census.code)
        ));
    }
    if parts.is_empty() {
        return "Nothing to show: the script is empty".to_string();
    }
    format!(
        "{} block{}: {}",
        census.blocks(),
        crate::ui::widgets::plural_suffix(census.blocks()),
        parts.join(", ")
    )
}

fn body_ui(ui: &mut Ui, body: &mut Body, ctx: &mut Ctx) -> bool {
    let mut edited = false;
    let indent = ctx.indent();
    let mut palette_block: Option<(Block, String)> = None;
    let mut i = 0;
    while i < body.items.len() {
        if i >= MAX_ITEMS_PER_BODY {
            ui.label(
                RichText::new(format!(
                    "… and {} more statement{} in this body, not drawn (the text view shows them)",
                    body.items.len() - MAX_ITEMS_PER_BODY,
                    crate::ui::widgets::plural_suffix(body.items.len() - MAX_ITEMS_PER_BODY)
                ))
                .small()
                .weak(),
            );
            break;
        }
        let action = {
            let Some(item) = body.items.get_mut(i) else {
                break;
            };
            ui.push_id(("script_block", i), |ui| item_ui(ui, item, ctx))
                .inner
        };
        match action {
            Action::None => {}
            Action::Up => {
                if i > 0 {
                    body.items.swap(i, i - 1);
                    edited = true;
                }
                i += 1;
                continue;
            }
            Action::Down => {
                if i + 1 < body.items.len() {
                    body.items.swap(i, i + 1);
                    edited = true;
                }
                i += 1;
                continue;
            }
            // EDAUD-18: a block — a dialog's Say or Answer line among them — copies below
            // itself, so the line a modder wants to vary is there to change.
            Action::Duplicate => {
                if body.items.len() < MAX_ITEMS_PER_BODY {
                    if let Some(item) = body.items.get(i) {
                        let copy = item.clone();
                        body.items.insert(i + 1, copy);
                        edited = true;
                        i += 2;
                        continue;
                    }
                }
                i += 1;
                continue;
            }
            Action::Remove => {
                body.items.remove(i);
                edited = true;
                continue;
            }
        }
        i += 1;
    }
    if ctx.editable {
        ui.push_id("script_block_add", |ui| {
            ui.menu_button("+ block", |ui| {
                palette_block = palette(ui, ctx);
            });
        });
    }
    if let Some((block, note)) = palette_block {
        let lead = body.lead_for_new(&indent);
        body.items.push(Item::new(lead, block));
        edited = true;
        *ctx.notice = note;
    }
    if edited {
        ctx.edited = true;
    }
    edited
}

fn item_ui(ui: &mut Ui, item: &mut Item, ctx: &mut Ctx) -> Action {
    let mut action = Action::None;
    let mut edited = false;
    card(ui).show(ui, |ui| {
        ui.set_min_width(ui.available_width());
        ui.horizontal_wrapped(|ui| {
            if ctx.editable {
                if widgets::button(ui, ButtonKind::Ghost, None, "Up", true, "move up").clicked() {
                    action = Action::Up;
                }
                if widgets::button(ui, ButtonKind::Ghost, None, "Down", true, "move down").clicked()
                {
                    action = Action::Down;
                }
                if widgets::button(
                    ui,
                    ButtonKind::Ghost,
                    None,
                    "Duplicate",
                    true,
                    "copy this block below itself",
                )
                .clicked()
                {
                    action = Action::Duplicate;
                }
                if widgets::icon_button(ui, Icon::Trash, "remove this block", true).clicked() {
                    action = Action::Remove;
                }
            }
            ui.label(RichText::new(item.block.label()).small().weak());
            ui.strong(item.block.title());
            if item.block.is_verbatim() {
                ui.label(RichText::new("as written").small().weak());
            }
        });
        edited |= block_ui(ui, &mut item.block, ctx);
    });
    if edited {
        item.block.forget_raw();
        ctx.edited = true;
    }
    action
}

/// The kit's card: the frame one block, and each nested value, is drawn in.
fn card(ui: &Ui) -> egui::Frame {
    let theme = style::theme(ui.ctx());
    egui::Frame::NONE
        .fill(theme.bg2)
        .stroke(egui::Stroke::new(1.0, theme.line))
        .corner_radius(egui::CornerRadius::same(style::RADIUS_LARGE))
        .inner_margin(egui::Margin::same(style::SPACE_2 as i8))
}

/// Draw one block's parameters and its bodies. Returns whether anything in it changed.
fn block_ui(ui: &mut Ui, block: &mut Block, ctx: &mut Ctx) -> bool {
    let mut edited = false;
    match &mut block.kind {
        Kind::Function(f) => {
            ui.horizontal_wrapped(|ui| {
                ui.label("header");
                edited |= text_field(ui, &mut f.header, ctx.editable, 480.0);
            });
            ctx.depth += 1;
            edited |= body_ui(ui, &mut f.body, ctx);
            ctx.depth -= 1;
        }
        Kind::If(i) => {
            for (n, arm) in i.arms.iter_mut().enumerate() {
                ui.horizontal_wrapped(|ui| {
                    ui.label(if n == 0 { "if" } else { "elseif" });
                    edited |= text_field(ui, &mut arm.cond, ctx.editable, 320.0);
                    ui.label("then");
                });
                ctx.depth += 1;
                edited |= body_ui(ui, &mut arm.body, ctx);
                ctx.depth -= 1;
            }
            if let Some(otherwise) = &mut i.otherwise {
                ui.label("else");
                ctx.depth += 1;
                edited |= body_ui(ui, otherwise, ctx);
                ctx.depth -= 1;
            }
        }
        Kind::Loop(l) => {
            ui.horizontal_wrapped(|ui| {
                ui.label("header");
                edited |= text_field(ui, &mut l.header, ctx.editable, 360.0);
            });
            ctx.depth += 1;
            edited |= body_ui(ui, &mut l.body, ctx);
            ctx.depth -= 1;
            ui.label(RichText::new(l.ending.as_str()).monospace().small());
        }
        Kind::Assign(a) => {
            ui.horizontal_wrapped(|ui| {
                let mut local = a.local;
                if widgets::checkbox(ui, ctx.editable, &mut local, "local").changed() {
                    a.local = local;
                    edited = true;
                }
                edited |= text_field(ui, &mut a.target, ctx.editable, 160.0);
                ui.label("=");
            });
            edited |= values_ui(ui, &mut a.values, ctx);
        }
        Kind::Return(r) => {
            edited |= values_ui(ui, &mut r.values, ctx);
        }
        Kind::Call(call) => {
            edited |= call_ui(ui, call, ctx);
        }
        Kind::Code(text) => {
            let rows = text.lines().count().clamp(1, 12);
            if multiline_field(ui, text, ctx.editable, rows) {
                edited = true;
            }
        }
    }
    if edited {
        block.forget_raw();
    }
    edited
}

fn call_ui(ui: &mut Ui, call: &mut Call, ctx: &mut Ctx) -> bool {
    let mut edited = false;
    // What the call's parameters mean: fields and defaults from the schema, so the rows get
    // their names, kinds and pickers.
    let sch = schema::for_call(ctx.api, &call.target);
    ui.horizontal_wrapped(|ui| {
        ui.label(RichText::new("call").small().weak());
        edited |= text_field(ui, &mut call.target, ctx.editable, 220.0);
        ui.label(RichText::new(sch.title.as_str()).small().weak());
        match &mut call.args {
            Args::Table(fields) => {
                if ui
                    .add_enabled(ctx.editable, egui::Button::new("+ field"))
                    .on_hover_text("add a named parameter")
                    .clicked()
                {
                    fields.push(Field {
                        key: Some("Name".to_string()),
                        value: Expr::Raw("0".to_string()),
                    });
                    edited = true;
                    *ctx.notice = "Added a field with a placeholder value".to_string();
                }
            }
            Args::Positional(args) => {
                if ui
                    .add_enabled(ctx.editable, egui::Button::new("+ argument"))
                    .clicked()
                {
                    args.push(Expr::Raw("nil".to_string()));
                    edited = true;
                }
                if args.is_empty() {
                    ui.label(RichText::new("no arguments").small().weak());
                }
            }
        }
    });
    match &mut call.args {
        Args::Table(fields) => {
            edited |= fields_ui(ui, fields, ctx, &sch);
        }
        Args::Positional(args) => {
            let mut remove: Option<usize> = None;
            for (n, value) in args.iter_mut().enumerate() {
                let param = sch.positional.get(n);
                let label = match param {
                    Some(param) => param.name.clone(),
                    None => (n + 1).to_string(),
                };
                edited |= value_row(ui, &label, value, ctx, &mut remove, n, true, param);
                if let Some(param) = param {
                    if ctx.open_picker.as_deref() == Some(param.name.as_str()) {
                        if let Expr::Raw(raw) = value {
                            let kind = catalog_kind(param.kind);
                            ui.indent(("script_picker_arg", n), |ui| {
                                edited |= catalog_picker(ui, raw, kind, ctx);
                            });
                        }
                    }
                }
            }
            if let Some(n) = remove {
                args.remove(n);
                edited = true;
            }
        }
    }
    edited
}

fn fields_ui(ui: &mut Ui, fields: &mut Vec<Field>, ctx: &mut Ctx, sch: &CallSchema) -> bool {
    let mut edited = false;
    let mut remove: Option<usize> = None;
    for (n, field) in fields.iter_mut().enumerate() {
        let param = field
            .key
            .as_deref()
            .and_then(|key| sch.fields.iter().find(|p| p.name.eq_ignore_ascii_case(key)));
        let below = is_block_value(&field.value);
        ui.horizontal_wrapped(|ui| {
            match &mut field.key {
                Some(key) => {
                    if let Some(param) = param {
                        // A known parameter keeps its name: it is the game's, not ours to type.
                        ui.strong(param.name.clone());
                        ui.label(RichText::new(param.kind.label()).small().weak());
                    } else {
                        edited |= text_field(ui, key, ctx.editable, 120.0);
                    }
                    ui.label("=");
                }
                None => {
                    ui.label(RichText::new(if below { "(element)" } else { "·" }).weak());
                }
            }
            if below {
                ui.label(RichText::new(value_kind(&field.value)).small().weak());
                if let Expr::Raw(text) = &field.value {
                    let preview = preview_line(text, 48);
                    if !preview.is_empty() {
                        ui.label(RichText::new(preview).small().weak().monospace());
                    }
                }
            } else {
                edited |= expr_ui(ui, &mut field.value, ctx, param);
            }
            if ctx.editable && ui.small_button("remove").clicked() {
                remove = Some(n);
            }
        });
        if below {
            ui.indent(("script_field", n), |ui| {
                edited |= block_value(ui, &mut field.value, ctx, param);
            });
        }
        if let Some(param) = param {
            if ctx.open_picker.as_deref() == Some(param.name.as_str()) {
                if let Expr::Raw(value) = &mut field.value {
                    let kind = catalog_kind(param.kind);
                    ui.indent(("script_picker", n), |ui| {
                        edited |= catalog_picker(ui, value, kind, ctx);
                    });
                }
            }
        }
    }
    if let Some(n) = remove {
        fields.remove(n);
        edited = true;
    }
    edited
}

fn values_ui(ui: &mut Ui, values: &mut [Expr], ctx: &mut Ctx) -> bool {
    let mut edited = false;
    for (n, value) in values.iter_mut().enumerate() {
        let mut remove = None;
        edited |= value_row(ui, "", value, ctx, &mut remove, n, false, None);
    }
    edited
}

/// One value in a row, with a prefix label (an argument's name, or nothing): on the row when it
/// is one line, under the row when it is a block of its own ([`is_block_value`]). `remove` is
/// set to `n` when its button is pressed (the caller does the removal, because the vector is
/// borrowed here); `removable` draws that button. `param` carries the value's kind.
#[allow(clippy::too_many_arguments)]
fn value_row(
    ui: &mut Ui,
    prefix: &str,
    value: &mut Expr,
    ctx: &mut Ctx,
    remove: &mut Option<usize>,
    n: usize,
    removable: bool,
    param: Option<&Param>,
) -> bool {
    let mut edited = false;
    let below = is_block_value(value);
    ui.horizontal_wrapped(|ui| {
        if !prefix.is_empty() {
            if let Some(param) = param {
                ui.strong(param.name.clone());
                ui.label(RichText::new(param.kind.label()).small().weak());
            } else {
                ui.label(RichText::new(prefix).small().weak());
            }
        }
        if below {
            ui.label(RichText::new(value_kind(value)).small().weak());
            if let Expr::Raw(text) = value {
                let preview = preview_line(text, 48);
                if !preview.is_empty() {
                    ui.label(RichText::new(preview).small().weak().monospace());
                }
            }
        } else {
            edited |= expr_ui(ui, value, ctx, param);
        }
        if removable && ctx.editable && ui.small_button("remove").clicked() {
            *remove = Some(n);
        }
    });
    if below {
        ui.indent(("script_value", n), |ui| {
            edited |= block_value(ui, value, ctx, param);
        });
    }
    edited
}

/// Whether a value needs a block of its own under its key: a long string that spans lines, a
/// nested call, or a nested table. Everything else fits on the row.
fn is_block_value(value: &Expr) -> bool {
    !matches!(value, Expr::Raw(text) if !text.contains('\n'))
}

/// The kind of a block value, for the label on its key's row.
fn value_kind(value: &Expr) -> &'static str {
    match value {
        Expr::Raw(_) => "long string",
        Expr::Call(_) => "call",
        Expr::List(_) => "table",
    }
}

/// The first non-empty line of a value, control characters drawn as spaces and cut to `max`
/// characters: enough to recognise the value in the tree without opening its field.
fn preview_line(text: &str, max: usize) -> String {
    let first = text
        .lines()
        .map(|line| line.trim())
        .find(|line| !line.is_empty() && *line != "[[" && *line != "]]")
        .unwrap_or("");
    highlight::drawable(first).chars().take(max).collect()
}

/// The width of a one-line value field: what is left on the row (room is kept for the button
/// beside it), so a dialog line reads instead of being cut at a fixed 240 px.
fn inline_value_width(ui: &Ui) -> f32 {
    (ui.available_width() - 90.0).clamp(140.0, 520.0)
}

/// A value drawn under its key: a long string as a collapsible code field, a call or a table as
/// a frame of its own.
fn block_value(ui: &mut Ui, value: &mut Expr, ctx: &mut Ctx, param: Option<&Param>) -> bool {
    match value {
        Expr::Raw(text) => multiline_value(ui, text, ctx.editable),
        other => expr_ui(ui, other, ctx, param),
    }
}

/// A long string that spans lines: a collapsed field named by its size, opened to a code editor.
/// The editor draws tabs and other control characters as spaces (`highlight::drawable`), so a
/// tab-indented value is not a row of boxes; the text itself is not touched.
fn multiline_value(ui: &mut Ui, text: &mut String, editable: bool) -> bool {
    let lines = text.lines().count();
    let bytes = text.len();
    let mut edited = false;
    egui::CollapsingHeader::new(format!(
        "value: {lines} line{}, {bytes} bytes",
        crate::ui::widgets::plural_suffix(lines)
    ))
    .show(ui, |ui| {
        edited |= multiline_field(ui, text, editable, lines.clamp(3, 16));
    });
    edited
}

/// One value: drawn by its parameter's kind where the schema knows it — a checkbox for
/// yes/no, a dropdown for a choice, a picker for an id — or a text field.
fn expr_ui(ui: &mut Ui, value: &mut Expr, ctx: &mut Ctx, param: Option<&Param>) -> bool {
    match value {
        Expr::Raw(text) => raw_value_ui(ui, text, param, ctx),
        Expr::Call(call) => {
            if ctx.depth >= MAX_NESTING {
                ui.label(RichText::new(call.inline_text()).monospace().small());
                return false;
            }
            let mut edited = false;
            card(ui).show(ui, |ui| {
                edited |= call_ui(ui, call, ctx);
            });
            edited
        }
        Expr::List(fields) => {
            if ctx.depth >= MAX_NESTING {
                let text = Expr::List(fields.clone()).inline_text();
                ui.label(RichText::new(text).monospace().small());
                return false;
            }
            let mut edited = false;
            card(ui).show(ui, |ui| {
                ui.label(RichText::new("table").small().weak());
                // A nested table has no schema of its own: plain rows.
                let empty = CallSchema::default();
                edited |= fields_ui(ui, fields, ctx, &empty);
            });
            edited
        }
    }
}

/// A one-line value with a known kind. Every editor writes the value as Lua text, so the block
/// prints the same way it always did.
fn raw_value_ui(ui: &mut Ui, text: &mut String, param: Option<&Param>, ctx: &mut Ctx) -> bool {
    let Some(param) = param else {
        let width = inline_value_width(ui);
        return text_field(ui, text, ctx.editable, width);
    };
    let mut edited = false;
    match param.kind {
        ParamKind::Boolean if is_bool_literal(text) => {
            let mut value = text.eq_ignore_ascii_case("true");
            widgets::checkbox(ui, ctx.editable, &mut value, "")
                .on_hover_text(format!("{}: yes or no", param.name));
            let new_text = if value { "true" } else { "false" }.to_string();
            if *text != new_text {
                *text = new_text;
                edited = true;
            }
        }
        ParamKind::Enum if !param.candidates.is_empty() && is_identifier_or_empty(text) => {
            let id = egui::Id::unique(("script_enum", param.name.clone(), text.clone()));
            let shown = current_or_empty(text).to_string();
            let width = ComboWidth::Fixed(inline_value_width(ui).min(220.0));
            widgets::combo(ui, id, &shown, width, |ui| {
                let current_value = text.trim().to_string();
                if !current_value.is_empty()
                    && !param.candidates.iter().any(|c| c == &current_value)
                {
                    // The value as written, when the shipped scripts never used it: kept,
                    // and listed first so it is clear what is set now.
                    ui.label(
                        RichText::new(format!("{current_value} (as written)"))
                            .small()
                            .weak(),
                    );
                }
                let mut chosen: Option<String> = None;
                for candidate in &param.candidates {
                    if ui
                        .selectable_label(current_value.as_str() == candidate.as_str(), candidate)
                        .clicked()
                    {
                        chosen = Some(candidate.clone());
                    }
                }
                if let Some(candidate) = chosen {
                    *text = candidate;
                    edited = true;
                }
            });
            ui.response().on_hover_text(format!(
                "{}: one of the values the shipped scripts use",
                param.name
            ));
        }
        ParamKind::Unit | ParamKind::Item | ParamKind::Spell | ParamKind::Building
            if ctx.catalog.entries(catalog_kind(param.kind)).is_empty() =>
        {
            // No catalogue loaded: the id stays a number with a hint.
            edited |= hinted_field(ui, text, param, ctx);
        }
        ParamKind::Unit | ParamKind::Item | ParamKind::Spell | ParamKind::Building => {
            edited |= catalog_row(ui, text, param, ctx);
        }
        ParamKind::Variable if !ctx.variables.is_empty() && is_identifier_or_empty(text) => {
            let width = inline_value_width(ui).min(240.0);
            edited |= text_field(ui, text, ctx.editable, width * 0.55);
            let names: Vec<String> = ctx.variables.iter().map(|v| v.name.clone()).collect();
            edited |= pick_dropdown(
                ui,
                text,
                param,
                &names,
                "the variables this script declares",
            );
        }
        _ => {
            edited |= hinted_field(ui, text, param, ctx);
        }
    }
    edited
}

/// A text field whose hover text says what the value means, with its kind beside it.
fn hinted_field(ui: &mut Ui, text: &mut String, param: &Param, ctx: &mut Ctx) -> bool {
    let width = inline_value_width(ui);
    let font = field_font();
    let mut layouter = |ui: &Ui, buf: &dyn egui::TextBuffer, _wrap: f32| {
        let job = highlight::plain_job(
            buf.as_str(),
            &font,
            ui.visuals().text_color(),
            f32::INFINITY,
        );
        ui.painter().layout_job(job)
    };
    let hint = if param.advanced {
        format!(
            "{}: nothing is known about this value in the shipped scripts - type the Lua text",
            param.name
        )
    } else {
        format!("{}: a {}", param.name, param.kind.label())
    };
    let response = ui.add_enabled(
        ctx.editable,
        crate::ui::widgets::line_edit(text)
            .font(egui::TextStyle::Monospace)
            .desired_width(width)
            .layouter(&mut layouter),
    );
    let changed = response.changed();
    response.on_hover_text(hint);
    changed
}

/// A value the catalogue can name: the id, its name beside it, and a picker drawer with a
/// search field over the catalogue's entries of that kind.
fn catalog_row(ui: &mut Ui, text: &mut String, param: &Param, ctx: &mut Ctx) -> bool {
    let mut edited = false;
    let width = inline_value_width(ui).min(160.0);
    edited |= text_field(ui, text, ctx.editable, width);
    // The name the catalogue gives the id, so the user reads what the value means.
    if let Ok(id) = text.trim().parse::<u16>() {
        if let Some(entry) = ctx.catalog.entry(catalog_kind(param.kind), id) {
            ui.label(RichText::new(entry.name.as_str()).small().weak());
        }
    }
    let picker_id = param.name.clone();
    let open = ctx.open_picker.as_deref() == Some(picker_id.as_str());
    if ui
        .add_enabled(
            ctx.editable,
            egui::Button::new(if open { "close" } else { "pick…" }).small(),
        )
        .on_hover_text(format!(
            "search the catalogue's {}",
            catalog_kind(param.kind).key()
        ))
        .clicked()
    {
        if open {
            *ctx.open_picker = None;
        } else {
            *ctx.open_picker = Some(picker_id.clone());
            ctx.picker_search.clear();
        }
    }
    edited
}

/// The catalogue picker itself: a search field and the matching entries, id first.
fn catalog_picker(
    ui: &mut Ui,
    text: &mut String,
    kind: crate::catalog::Kind,
    ctx: &mut Ctx,
) -> bool {
    let mut edited = false;
    ui.horizontal_wrapped(|ui| {
        // The one search field (EDAUD-13).
        crate::ui::widgets::search_field(ui, ctx.picker_search, "Search the catalogue");
        ui.label(RichText::new(kind.singular()).small().weak());
    });
    let search = ctx.picker_search.trim().to_string();
    let entries = ctx.catalog.entries(kind);
    let mut shown = 0;
    for entry in entries {
        if shown >= PICKER_LIMIT {
            ui.label(
                RichText::new(format!(
                    "… {} more - type more of the name to narrow the list",
                    entries.len() - shown
                ))
                .small()
                .weak(),
            );
            break;
        }
        if !search.is_empty() && !crate::ui::widgets::search_matches(&search, &entry.haystack()) {
            continue;
        }
        shown += 1;
        let label = format!("{}  (id {})", entry.name, entry.id);
        if ui
            .selectable_label(false, label)
            .on_hover_text(entry.subtitle.clone())
            .clicked()
        {
            *text = entry.id.to_string();
            edited = true;
        }
    }
    if shown == 0 {
        ui.label(RichText::new("nothing matches").small().weak());
    }
    edited
}

/// A small dropdown that offers `choices` for `text` and keeps the text field editable.
fn pick_dropdown(
    ui: &mut Ui,
    text: &mut String,
    param: &Param,
    choices: &[String],
    hint: &str,
) -> bool {
    let mut edited = false;
    let id = egui::Id::unique(("script_pick", param.name.clone(), text.clone()));
    widgets::combo(ui, id, "pick…", ComboWidth::Fixed(60.0), |ui| {
        for choice in choices {
            if ui
                .selectable_label(text.as_str() == choice.as_str(), choice)
                .clicked()
            {
                *text = choice.clone();
                edited = true;
            }
        }
    });
    ui.response().on_hover_text(hint);
    edited
}

fn catalog_kind(kind: ParamKind) -> crate::catalog::Kind {
    match kind {
        ParamKind::Unit | ParamKind::Npc => crate::catalog::Kind::Units,
        ParamKind::Item => crate::catalog::Kind::Items,
        ParamKind::Spell => crate::catalog::Kind::Spells,
        ParamKind::Building => crate::catalog::Kind::Buildings,
        _ => crate::catalog::Kind::Objects,
    }
}

fn is_bool_literal(text: &str) -> bool {
    text.trim().eq_ignore_ascii_case("true") || text.trim().eq_ignore_ascii_case("false")
}

fn is_identifier_or_empty(text: &str) -> bool {
    let t = text.trim();
    t.is_empty()
        || (t
            .chars()
            .next()
            .is_some_and(|c| c.is_ascii_alphabetic() || c == '_')
            && t.chars().all(|c| c.is_ascii_alphanumeric() || c == '_'))
}

fn current_or_empty(text: &str) -> &str {
    let t = text.trim();
    if t.is_empty() {
        "(choose)"
    } else {
        t
    }
}

/// The font the block view's fields draw in.
fn field_font() -> FontId {
    FontId::monospace(14.0)
}

/// A one-line field. Its text is drawn with control characters as spaces
/// ([`highlight::drawable`]), so a stray tab in a value is not a tofu box and the caret still
/// lines up with the text. It does not wrap: a long statement header scrolls inside the field
/// instead of breaking into a second line and growing the row.
fn text_field(ui: &mut Ui, text: &mut String, editable: bool, width: f32) -> bool {
    let font = field_font();
    let mut layouter = |ui: &Ui, buf: &dyn egui::TextBuffer, _wrap: f32| {
        let job = highlight::plain_job(
            buf.as_str(),
            &font,
            ui.visuals().text_color(),
            f32::INFINITY,
        );
        ui.painter().layout_job(job)
    };
    ui.add_enabled(
        editable,
        crate::ui::widgets::line_edit(text)
            .font(egui::TextStyle::Monospace)
            .desired_width(width)
            .layouter(&mut layouter),
    )
    .changed()
}

/// A field of several lines, for a value that spans lines (a long string) or a code block:
/// newlines are row breaks, control characters are drawn as spaces.
fn multiline_field(ui: &mut Ui, text: &mut String, editable: bool, rows: usize) -> bool {
    let font = field_font();
    let rows = rows.max(1);
    let mut layouter = |ui: &Ui, buf: &dyn egui::TextBuffer, wrap: f32| {
        let job = highlight::plain_job(buf.as_str(), &font, ui.visuals().text_color(), wrap);
        ui.painter().layout_job(job)
    };
    ui.add_enabled(
        editable,
        TextEdit::multiline(text)
            .font(egui::TextStyle::Monospace)
            .desired_width(f32::INFINITY)
            .desired_rows(rows)
            .layouter(&mut layouter),
    )
    .changed()
}

/// The right bar: patterns first (ready-made structures), then the game's calls by intent
/// ("Quests", "Dialog", ...) and by family, then this script's own calls and its variables.
/// A click inserts a ready block with defaults.
fn bar_ui(ui: &mut Ui, view: &mut BlockView, bar: &mut Bar, editable: bool, api: &ApiIndex) {
    ui.add_enabled_ui(editable, |ui| {
        crate::ui::widgets::search_field(ui, &mut view.bar_search, "Search blocks by name")
    });
    let search = view.bar_search.to_ascii_lowercase();
    let matches = |name: &str, title: &str| {
        search.is_empty()
            || name.to_ascii_lowercase().contains(&search)
            || title.to_ascii_lowercase().contains(&search)
    };
    ScrollArea::vertical()
        .id_salt("script_block_bar_list")
        .auto_shrink([false, true])
        .show(ui, |ui| {
            // Patterns: whole structures, inserted as ordinary blocks.
            ui.label(RichText::new("Patterns").small().strong());
            for preset in super::presets::all() {
                if !matches(preset.name, preset.name) {
                    continue;
                }
                if ui
                    .add_enabled(editable, egui::Button::new(preset.name).small())
                    .on_hover_text(preset.description)
                    .clicked()
                {
                    bar.insert = Some(preset.blocks());
                    view.notice.clear();
                }
            }
            ui.separator();
            // The game's calls by intent, plain language first.
            for (intent, hint) in schema::INTENTS {
                let entries = schema::intent_entries(api, intent);
                let shown: Vec<&schema::BarEntry> = entries
                    .iter()
                    .filter(|entry| matches(&entry.name, &entry.title))
                    .collect();
                if shown.is_empty() {
                    continue;
                }
                ui.push_id(intent, |ui| {
                    egui::CollapsingHeader::new(format!("{intent} ({})", shown.len()))
                        .id_salt(intent)
                        .show(ui, |ui| {
                            ui.label(RichText::new(hint).small().weak());
                            for entry in shown {
                                bar_entry_row(ui, entry, editable, api, &mut bar.insert);
                            }
                        });
                });
            }
            ui.separator();
            // The register by family, for everything the intents do not name.
            ui.label(RichText::new("All calls by family").small().strong());
            for (family, entries) in families(api) {
                let shown: Vec<&&ApiEntry> = entries
                    .iter()
                    .filter(|entry| matches(entry.name, entry.qualified().as_str()))
                    .collect();
                if shown.is_empty() {
                    continue;
                }
                ui.push_id(family, |ui| {
                    egui::CollapsingHeader::new(format!("{family} ({})", shown.len()))
                        .id_salt(family)
                        .show(ui, |ui| {
                            for entry in shown {
                                bar_entry_row(
                                    ui,
                                    &schema::BarEntry {
                                        name: entry.name.to_string(),
                                        title: schema::plain_title(entry.name),
                                        description: entry.doc.clone(),
                                    },
                                    editable,
                                    api,
                                    &mut bar.insert,
                                );
                            }
                        });
                });
            }
            ui.separator();
            variables_bar(ui, view, bar, editable);
        });
}

/// One call of the bar: its plain title, its Lua name under it, click to insert.
fn bar_entry_row(
    ui: &mut Ui,
    entry: &schema::BarEntry,
    editable: bool,
    api: &ApiIndex,
    insert: &mut Option<Vec<Block>>,
) {
    let label = format!("{}  ({})", entry.title, entry.name);
    if ui
        .add_enabled(editable, egui::Button::new(label).small())
        .on_hover_text(entry.description.clone())
        .clicked()
    {
        *insert = Some(vec![Block::new(Kind::Call(call_for_name(
            api,
            &entry.name,
        )))]);
    }
}

/// The variables of the script: what the fields of kind *variable* can pick, with declare and
/// rename. A rename rewrites whole words outside strings, in the whole file.
fn variables_bar(ui: &mut Ui, view: &mut BlockView, bar: &mut Bar, editable: bool) {
    ui.label(RichText::new("Variables").small().strong());
    ui.label(
        RichText::new("the names this script sets; a field of kind variable can pick one of them")
            .small()
            .weak(),
    );
    if widgets::button(
        ui,
        ButtonKind::Default,
        Some(Icon::Plus),
        "Declare a variable",
        editable,
        "adds `local Name = 0` at the end of the script; rename it to what it means",
    )
    .clicked()
    {
        let mut name = "NewVariable".to_string();
        let mut n = 2;
        while view.variables.iter().any(|v| v.name == name) {
            name = format!("NewVariable{n}");
            n += 1;
        }
        bar.insert = Some(vec![Block::new(Kind::Assign(Assign {
            local: true,
            target: name,
            values: vec![Expr::Raw("0".to_string())],
        }))]);
    }
    for variable in view.variables.clone() {
        ui.push_id(("var", variable.name.clone()), |ui| {
            ui.horizontal_wrapped(|ui| {
                if variable.local {
                    ui.label(RichText::new("local").small().weak());
                }
                if view.renaming.as_deref() == Some(variable.name.as_str()) {
                    ui.label(RichText::new(&variable.name).small());
                } else {
                    ui.strong(variable.name.clone());
                }
                if ui
                    .add_enabled(editable, egui::Button::new("rename").small())
                    .on_hover_text("rename it everywhere in the script")
                    .clicked()
                {
                    view.renaming = Some(variable.name.clone());
                }
            });
            if view.renaming.as_deref() == Some(variable.name.as_str()) {
                ui.horizontal_wrapped(|ui| {
                    let mut proposed = variable.name.clone();
                    let field = ui.add_sized(
                        [140.0, 20.0],
                        crate::ui::widgets::line_edit(&mut proposed).hint_text("new name"),
                    );
                    let rename = widgets::button(
                        ui,
                        ButtonKind::Primary,
                        None,
                        "Rename",
                        true,
                        "rename it everywhere in the script (Enter)",
                    );
                    let ok = rename.clicked()
                        || (field.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter)));
                    if widgets::button(
                        ui,
                        ButtonKind::Ghost,
                        None,
                        "Cancel",
                        true,
                        "keep the old name",
                    )
                    .clicked()
                    {
                        view.renaming = None;
                    }
                    let valid = !proposed.trim().is_empty()
                        && proposed.trim() != variable.name
                        && proposed
                            .trim()
                            .chars()
                            .all(|c| c.is_ascii_alphanumeric() || c == '_')
                        && !proposed
                            .trim()
                            .chars()
                            .next()
                            .is_some_and(|c| c.is_ascii_digit());
                    if ok {
                        if !valid {
                            view.notice =
                                "A variable name is letters, digits and _ , not starting with a \
                                 digit"
                                    .to_string();
                        } else if view.rename_variable(&variable.name, proposed.trim()) {
                            view.notice = format!(
                                "Renamed {} to {} everywhere in the script",
                                variable.name,
                                proposed.trim()
                            );
                            bar.renamed = true;
                        }
                        view.renaming = None;
                    }
                });
            }
        });
    }
    if view.variables.is_empty() {
        ui.label(RichText::new("none yet").small().weak());
    }
}

/// The block palette: this script's own calls first (with the fields they use), then the game's
/// script API by family, from the same register the code view completes from. This is the
/// per-body "+ block" menu; the right bar is the always-visible version.
fn palette(ui: &mut Ui, ctx: &mut Ctx) -> Option<(Block, String)> {
    let mut chosen: Option<(Block, String)> = None;
    // The one search field (EDAUD-13), the one rule (EDAUD-15).
    crate::ui::widgets::search_field(ui, ctx.filter, "Filter the blocks");
    let filter = ctx.filter.trim().to_string();
    ScrollArea::vertical()
        .id_salt("script_block_palette")
        .max_height(360.0)
        .show(ui, |ui| {
            if !ctx.sigs.is_empty() {
                ui.label(RichText::new("this script's calls").small().strong());
                for signature in ctx.sigs.iter().take(PALETTE_CALLS) {
                    if !crate::ui::widgets::search_matches(&filter, &signature.name) {
                        continue;
                    }
                    let label = format!("{}  ({} use)", signature.name, signature.count);
                    if ui.button(label).clicked() {
                        let note = if signature.keys.is_empty() {
                            format!("Added {}: fill in its arguments", signature.name)
                        } else {
                            format!(
                                "Added {} with the {} field{} this script uses",
                                signature.name,
                                signature.keys.len(),
                                crate::ui::widgets::plural_suffix(signature.keys.len())
                            )
                        };
                        chosen = Some((block_from_signature(signature), note));
                    }
                }
                ui.separator();
            }
            ui.label(RichText::new("the game's script API").small().strong());
            for (family, entries) in families(ctx.api) {
                ui.push_id(family, |ui| {
                    egui::CollapsingHeader::new(family)
                        .id_salt(family)
                        .show(ui, |ui| {
                            for entry in entries {
                                if !crate::ui::widgets::search_matches(&filter, entry.name) {
                                    continue;
                                }
                                if ui
                                    .button(entry.name)
                                    .on_hover_text(entry.doc.clone())
                                    .clicked()
                                {
                                    let note = format!(
                                        "Added {} with its fields and defaults",
                                        entry.name
                                    );
                                    chosen = Some((
                                        Block::new(Kind::Call(call_for_name(ctx.api, entry.name))),
                                        note,
                                    ));
                                }
                            }
                        });
                });
            }
        });
    chosen
}

/// The register's entries grouped by family, in register order.
fn families(api: &ApiIndex) -> Vec<(&str, Vec<&ApiEntry>)> {
    let mut out: Vec<(&str, Vec<&ApiEntry>)> = Vec::new();
    for entry in api.entries() {
        match out.iter_mut().find(|(family, _)| *family == entry.family) {
            Some((_, entries)) => entries.push(entry),
            None => out.push((entry.family, vec![entry])),
        }
    }
    out
}

/// A block for a call the script already makes: the same fields, with placeholder values.
pub fn block_from_signature(signature: &Signature) -> Block {
    let call = if signature.keys.is_empty() {
        Call::empty(signature.name.clone())
    } else {
        Call {
            target: signature.name.clone(),
            args: Args::Table(
                signature
                    .keys
                    .iter()
                    .map(|key| Field {
                        key: Some(key.clone()),
                        value: Expr::Raw("0".to_string()),
                    })
                    .collect(),
            ),
        }
    };
    Block::new(Kind::Call(call))
}

/// A block for a name of the game's script API: its fields from the schema, with each
/// parameter's default value, so an inserted block is filled in and not empty.
pub fn call_for_name(api: &ApiIndex, name: &str) -> Call {
    let sch = schema::for_call(api, name);
    let default = |param: &Param| -> Expr {
        let text = if param.default.is_empty() {
            match param.kind {
                ParamKind::Text | ParamKind::TextTag | ParamKind::Handler => "\"\"".to_string(),
                ParamKind::Enum => param
                    .candidates
                    .first()
                    .cloned()
                    .unwrap_or_else(|| "0".to_string()),
                _ => "0".to_string(),
            }
        } else {
            param.default.clone()
        };
        Expr::Raw(text)
    };
    if !sch.fields.is_empty() {
        Call {
            target: name.to_string(),
            args: Args::Table(
                sch.fields
                    .iter()
                    .map(|param| Field {
                        key: Some(param.name.clone()),
                        value: default(param),
                    })
                    .collect(),
            ),
        }
    } else if !sch.positional.is_empty() {
        Call {
            target: name.to_string(),
            args: Args::Positional(sch.positional.iter().map(default).collect()),
        }
    } else {
        Call::empty(name)
    }
}

/// The variables the script declares, in file order: every plain-name assignment (`Gold = 0`,
/// `local Found = false`). Dotted and indexed targets are expressions, not names.
fn collect_variables(tree: &Tree) -> Vec<VariableDecl> {
    let mut out: Vec<VariableDecl> = Vec::new();
    walk_variables(&tree.body, &mut out);
    out
}

fn walk_variables(body: &Body, out: &mut Vec<VariableDecl>) {
    for item in &body.items {
        match &item.block.kind {
            Kind::Assign(a) => {
                let name = a.target.trim();
                let plain = !name.is_empty()
                    && name.chars().all(|c| c.is_ascii_alphanumeric() || c == '_')
                    && !name.chars().next().is_some_and(|c| c.is_ascii_digit());
                if plain && out.iter().all(|v| v.name != name) {
                    out.push(VariableDecl {
                        name: name.to_string(),
                        local: a.local,
                    });
                }
            }
            Kind::Function(f) => walk_variables(&f.body, out),
            Kind::If(i) => {
                for arm in &i.arms {
                    walk_variables(&arm.body, out);
                }
                if let Some(otherwise) = &i.otherwise {
                    walk_variables(otherwise, out);
                }
            }
            Kind::Loop(l) => walk_variables(&l.body, out),
            _ => {}
        }
    }
}

/// `text` with every whole-word `from` replaced by `to`, outside string literals (a dialog
/// line that happens to contain the word is not rewritten). `None` when nothing was replaced.
fn replace_word_outside_strings(text: &str, from: &str, to: &str) -> Option<String> {
    if from.is_empty() || from == to {
        return None;
    }
    let chars: Vec<char> = text.chars().collect();
    let at = |i: usize| chars.get(i).copied();
    let is_word = |c: char| c.is_ascii_alphanumeric() || c == '_';
    let mut out = String::with_capacity(text.len());
    let mut found = false;
    let mut i = 0;
    while let Some(c) = at(i) {
        if c == '"' || c == '\'' {
            // A quoted string: copied verbatim, escapes included.
            out.push(c);
            i += 1;
            while let Some(inner) = at(i) {
                if inner == '\'' {
                    if let Some(escaped) = at(i + 1) {
                        out.push(inner);
                        out.push(escaped);
                        i += 2;
                        continue;
                    }
                }
                out.push(inner);
                i += 1;
                if inner == c {
                    break;
                }
            }
            continue;
        }
        if c == '[' && at(i + 1) == Some('[') {
            // A long string: copied verbatim up to its `]]`.
            out.push_str("[[");
            i += 2;
            while let Some(inner) = at(i) {
                if inner == ']' && at(i + 1) == Some(']') {
                    out.push_str("]]");
                    i += 2;
                    break;
                }
                out.push(inner);
                i += 1;
            }
            continue;
        }
        if is_word(c) {
            let start = i;
            while at(i).is_some_and(is_word) {
                i += 1;
            }
            let word_text: String = chars.get(start..i).unwrap_or(&[]).iter().collect();
            if word_text == from {
                let boundary_before = start == 0 || at(start - 1).is_none_or(|c| !is_word(c));
                let boundary_after = at(i).is_none_or(|c| !is_word(c));
                if boundary_before && boundary_after {
                    out.push_str(to);
                    found = true;
                    continue;
                }
            }
            out.push_str(&word_text);
            continue;
        }
        out.push(c);
        i += 1;
    }
    found.then_some(out)
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod tests {
    use super::*;

    #[test]
    fn the_tree_follows_the_buffer_text() {
        let mut view = BlockView::new();
        view.sync("A{}\n");
        assert_eq!(view.tree().body.items.len(), 1);
        // The same text does not re-parse (the notice it cleared stays cleared).
        view.notice = "note".to_string();
        view.sync("A{}\n");
        assert_eq!(view.notice, "note");
        view.sync("A{}\nB{}\n");
        assert_eq!(view.tree().body.items.len(), 2);
        assert!(view.notice.is_empty());
    }

    #[test]
    fn adopt_keeps_the_tree_and_the_text_together() {
        let mut view = BlockView::new();
        view.sync("A{}\n");
        let text = view.print();
        view.adopt(text.clone());
        assert_eq!(view.print(), text);
        view.sync(&text);
        assert_eq!(view.tree().body.items.len(), 1);
    }

    #[test]
    fn a_signature_block_carries_the_fields_the_script_uses() {
        let signature = Signature {
            name: "OnOneTimeEvent".to_string(),
            keys: vec!["Conditions".to_string(), "Actions".to_string()],
            count: 2,
        };
        let block = block_from_signature(&signature);
        let Kind::Call(call) = &block.kind else {
            panic!("not a call");
        };
        assert_eq!(call.target, "OnOneTimeEvent");
        let Args::Table(fields) = &call.args else {
            panic!("not a table call");
        };
        assert_eq!(fields.len(), 2);
        assert_eq!(fields[0].key.as_deref(), Some("Conditions"));
        let mut out = String::new();
        block.write(&mut out, "", "    ");
        assert_eq!(out, "OnOneTimeEvent{Conditions = 0, Actions = 0}");
    }

    #[test]
    fn an_api_entry_makes_a_filled_call() {
        let index = ApiIndex::new();
        let Some(entry) = index.entries().first() else {
            return;
        };
        let call = call_for_name(&index, entry.name);
        assert_eq!(call.target, entry.name);
        // The call prints to something the parser accepts again.
        let text = call.inline_text();
        let tree = Tree::parse(&format!(
            "{text}
"
        ));
        assert_eq!(tree.census().code, 0, "{text} does not parse as a block");
    }

    #[test]
    fn quest_state_inserts_with_its_fields_and_defaults() {
        let index = ApiIndex::new();
        let call = call_for_name(&index, "QuestState");
        let Args::Table(fields) = &call.args else {
            panic!("not a table call");
        };
        let quest_id = fields
            .iter()
            .find(|f| f.key.as_deref() == Some("QuestId"))
            .expect("QuestId in the schema");
        let Expr::Raw(value) = &quest_id.value else {
            panic!("no raw value");
        };
        assert_eq!(value, "0", "a number default");
        let state = fields
            .iter()
            .find(|f| f.key.as_deref() == Some("State"))
            .expect("State in the schema");
        let Expr::Raw(value) = &state.value else {
            panic!("no raw value");
        };
        assert_eq!(value, "StateActive", "the choice's first candidate");
    }

    #[test]
    fn the_view_draws_without_a_window() {
        // The frames, the fields, the palette and the code blocks are laid out through egui's own
        // context, so a layout panic (an invalid size inside a scroll area, a widget id clash)
        // shows up in the crate's tests rather than in the window.
        let text = "function f()\n    OnOneTimeEvent{Conditions = {QuestState{QuestId = 90}}, Actions = {Stop{}}, Note = [[a\tb\nc]]}\nend\nif x then\n    a, b = f()\nend\nbreak\n";
        let api = ApiIndex::new();
        let mut view = BlockView::new();
        view.sync(text);
        let ctx = egui::Context::default();
        for editable in [true, false] {
            let mut output = ctx.run_ui(egui::RawInput::default(), |ui| {
                let edited = view.show(ui, editable, &api, &Catalog::default());
                assert!(!edited, "drawing alone must not edit the script");
            });
            assert!(!output.shapes.is_empty(), "the view painted nothing");
            // Nothing uploads the font atlas here, so the deltas are dropped on purpose.
            output.textures_delta.clear();
        }
        assert_eq!(view.print(), text);
        assert_eq!(view.tree().census().code, 1);
    }

    #[test]
    fn renaming_a_variable_replaces_whole_words_outside_strings() {
        let mut view = BlockView::new();
        view.sync(
            "Gold = 0
function f()
    Say{String = \"Gold is Gold\"}
    GiveGold(Gold)
end
Goldberg = 1
",
        );
        assert!(view.rename_variable("Gold", "Coins"));
        let text = view.print();
        assert!(text.contains("Coins = 0"), "{text}");
        assert!(text.contains("GiveGold(Coins)"), "{text}");
        assert!(
            text.contains("\"Gold is Gold\""),
            "the dialog line is untouched: {text}"
        );
        assert!(
            text.contains("Goldberg = 1"),
            "a longer name is not a match: {text}"
        );
        // A name that does not occur changes nothing.
        assert!(!view.rename_variable("Missing", "Other"));
    }

    #[test]
    fn the_variables_list_holds_the_scripts_plain_assignments() {
        let mut view = BlockView::new();
        view.sync(
            "Gold = 0
local Found = false
a.b = 1
t[1] = 2
",
        );
        let names: Vec<&str> = view.variables().iter().map(|v| v.name.as_str()).collect();
        assert_eq!(
            names,
            vec!["Gold", "Found"],
            "dotted and indexed targets are not names"
        );
        assert!(view.variables()[1].local);
    }

    #[test]
    fn a_bar_insert_lands_at_the_end_and_keeps_the_rest_verbatim() {
        let mut view = BlockView::new();
        let before = "function f()
    Stop{}
end
";
        view.sync(before);
        let blocks = super::super::presets::all()[0].blocks();
        view.append_blocks(blocks);
        let text = view.print();
        assert!(
            text.starts_with(before),
            "everything before is unchanged: {text}"
        );
        assert!(
            text.contains("OnOneTimeEvent{Conditions = {}, Actions = {}}"),
            "{text}"
        );
        // What the bar added survives a re-parse.
        let reparsed = Tree::parse(&text);
        assert_eq!(reparsed.print(), text);
        assert_eq!(reparsed.census().code, 0);
    }

    #[test]
    fn a_value_that_spans_lines_is_drawn_as_a_block_of_lines() {
        let mut view = BlockView::new();
        view.sync("A{ Note = [[x\ty\nz]], Plain = 1 }\n");
        let tree = view.tree_mut();
        let Kind::Call(call) = &tree.body.items[0].block.kind else {
            panic!("not a call");
        };
        let Args::Table(fields) = &call.args else {
            panic!("not a table call");
        };
        assert!(
            is_block_value(&fields[0].value),
            "a long string with a newline"
        );
        assert_eq!(value_kind(&fields[0].value), "long string");
        assert!(!is_block_value(&fields[1].value), "a number");
        // Drawing a multi-line value never rewrites it.
        assert_eq!(view.print(), "A{ Note = [[x\ty\nz]], Plain = 1 }\n");
        // A nested table is a block of its own too, a plain value is not.
        view.sync("A{ T = { B{ C = 1 } }, N = 2 }\n");
        let tree = view.tree_mut();
        let Kind::Call(call) = &tree.body.items[0].block.kind else {
            panic!("not a call");
        };
        let Args::Table(fields) = &call.args else {
            panic!("not a table call");
        };
        assert!(is_block_value(&fields[0].value));
        assert_eq!(value_kind(&fields[0].value), "table");
        assert!(!is_block_value(&fields[1].value));
        assert_eq!(view.print(), "A{ T = { B{ C = 1 } }, N = 2 }\n");
    }

    #[test]
    fn families_cover_the_whole_register_once_each() {
        let index = ApiIndex::new();
        let grouped = families(&index);
        let total: usize = grouped.iter().map(|(_, entries)| entries.len()).sum();
        assert_eq!(total, index.len());
        let mut names: Vec<&str> = grouped.iter().map(|(family, _)| *family).collect();
        names.sort_unstable();
        let before = names.len();
        names.dedup();
        assert_eq!(names.len(), before);
    }
}
